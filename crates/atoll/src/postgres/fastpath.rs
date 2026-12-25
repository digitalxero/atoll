//! PostgreSQL's scalar FunctionCall / FunctionCallResponse cycle.
//! OIDs follow PostgreSQL 16's src/include/catalog/pg_proc.dat. The SQL here
//! is fixed and binds typed parameters, including NULLs, like a normal query.
use super::types;
use crate::{
    error::{Fault, Result},
    schema::{Cell, Kind},
    sql::Session,
};
use bytes::{BufMut, BytesMut};

fn invalid() -> Fault {
    Fault::new("08P01", "invalid function call")
}

fn take<const N: usize>(data: &mut &[u8]) -> Result<[u8; N]> {
    let (value, rest) = data.split_first_chunk().ok_or_else(invalid)?;
    *data = rest;
    Ok(*value)
}

struct Call {
    sql: &'static str,
    parameters: &'static [Kind],
    arguments: Vec<Cell>,
    binary: bool,
}

fn signature(oid: u32) -> Result<(&'static str, &'static [Kind])> {
    use Kind::*;
    Ok(match oid {
        65 => ("SELECT $1 = $2", &[Integer, Integer]),
        66 => ("SELECT $1 < $2", &[Integer, Integer]),
        67 => ("SELECT $1 = $2", &[Text, Text]),
        89 => ("SELECT version()", &[]),
        141 => ("SELECT $1 * $2", &[Integer, Integer]),
        154 => ("SELECT $1 / $2", &[Integer, Integer]),
        177 => ("SELECT $1 + $2", &[Integer, Integer]),
        181 => ("SELECT $1 - $2", &[Integer, Integer]),
        861 => ("SELECT current_database()", &[]),
        870 => ("SELECT lower($1)", &[Text]),
        871 => ("SELECT upper($1)", &[Text]),
        1257 | 1317 | 1381 => ("SELECT length($1)", &[Text]),
        1258 => ("SELECT $1 || $2", &[Text, Text]),
        1374 => ("SELECT octet_length($1)", &[Text]),
        1394 => ("SELECT abs($1)", &[Real]),
        1395 => ("SELECT abs($1)", &[Double]),
        1396 => ("SELECT abs($1)", &[Bigint]),
        1397 => ("SELECT abs($1)", &[Integer]),
        1398 => ("SELECT abs($1)", &[Smallint]),
        2026 => ("SELECT pg_backend_pid()", &[]),
        _ => return Err(Fault::new("42883", "unknown function OID")),
    })
}

fn parse(mut data: &[u8]) -> Result<Call> {
    let (sql, parameters) = signature(u32::from_be_bytes(take(&mut data)?))?;
    let count = usize::from(u16::from_be_bytes(take(&mut data)?));
    if count > parameters.len().max(1) {
        return Err(invalid());
    }
    let formats = (0..count)
        .map(|_| take(&mut data).map(i16::from_be_bytes))
        .collect::<Result<Vec<_>>>()?;
    let size = usize::from(u16::from_be_bytes(take(&mut data)?));
    if size != parameters.len() {
        return Err(Fault::new("42883", "wrong number of function arguments"));
    }
    let mut arguments = Vec::with_capacity(size);
    for (&kind, code) in parameters.iter().zip(types::formats(&formats, size)?) {
        let raw = match i32::from_be_bytes(take(&mut data)?) {
            -1 => None,
            v => {
                let size = usize::try_from(v).map_err(|_| invalid())?;
                let (value, rest) = data.split_at_checked(size).ok_or_else(invalid)?;
                data = rest;
                Some(value)
            }
        };
        arguments.push(types::decode(
            kind,
            raw,
            code == 1,
            types::pg_type(kind).oid(),
        )?);
    }
    let format = i16::from_be_bytes(take(&mut data)?);
    if !data.is_empty() || !matches!(format, 0 | 1) {
        return Err(invalid());
    }
    Ok(Call {
        sql,
        parameters,
        arguments,
        binary: format == 1,
    })
}

pub(super) async fn invoke(session: &mut Session, data: &[u8]) -> Result<BytesMut> {
    if session.failed() {
        return Err(Fault::new(
            "25P02",
            "transaction is aborted, roll back first",
        ));
    }
    let call = parse(data)?;
    let stmt = Session::parse(call.sql)?
        .pop()
        .ok_or_else(Fault::internal)?;
    let hints = call.parameters.iter().copied().map(Some).collect();
    let plan = session.prepare(stmt, hints).await?;
    let result = session.execute(&plan, &call.arguments).await?;
    let ([field], [row]) = (result.fields.as_slice(), result.rows.as_slice()) else {
        return Err(Fault::internal());
    };
    let [value] = row.as_slice() else {
        return Err(Fault::internal());
    };
    let mut out = BytesMut::new();
    out.put_u8(b'V');
    out.put_i32(0);
    types::encode(&mut out, field.kind, value, call.binary)?;
    let size = i32::try_from(out.len() - 1).map_err(|_| Fault::too_large())?;
    out[1..5].copy_from_slice(&size.to_be_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::postgres::{Codec, Frame};
    use pgwire::messages::{DecodeContext, ProtocolVersion};
    use tokio_util::codec::Decoder;

    #[test]
    fn handles_text_binary_and_null_parameters() {
        let mut data = BytesMut::new();
        data.put_u32(177);
        data.put_u16(2);
        data.put_u16(0);
        data.put_u16(1);
        data.put_u16(2);
        data.put_i32(2);
        data.extend_from_slice(b"17");
        data.put_i32(4);
        data.put_i32(25);
        data.put_i16(1);
        for i in 0..data.len() {
            assert!(parse(&data[..i]).is_err());
        }
        let call = parse(&data).unwrap();
        assert_eq!(call.arguments, [Some("17".into()), Some("25".into())]);
        assert!(call.binary);
        data.truncate(data.len() - 10);
        data.put_i32(-1);
        data.put_i16(0);
        let call = parse(&data).unwrap();
        assert_eq!(call.arguments, [Some("17".into()), None]);
        assert!(!call.binary);
        data.put_u8(0);
        assert!(parse(&data).is_err());
    }

    #[test]
    fn frame_is_atomic_and_retains_the_next_message() {
        let mut ctx = DecodeContext::new(ProtocolVersion::PROTOCOL3_2);
        ctx.awaiting_frontend_ssl = false;
        ctx.awaiting_frontend_startup = false;
        let mut codec = Codec(ctx);
        let mut data = BytesMut::from(&b"F\0\0\0\x0e\0\0\0Y\0\0\0\0\0"[..]);
        assert!(codec.decode(&mut data).unwrap().is_none());
        data.extend_from_slice(b"\0X\0\0\0\x04");
        let Some(Frame::Function(payload)) = codec.decode(&mut data).unwrap() else {
            panic!("function call missing")
        };
        assert_eq!(parse(&payload).unwrap().sql, "SELECT version()");
        assert!(matches!(
            codec.decode(&mut data),
            Ok(Some(Frame::Standard(super::super::Front::Terminate(_))))
        ));
        assert!(data.is_empty());
    }
}
