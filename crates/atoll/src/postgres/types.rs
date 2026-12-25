//! The wire codecs use the same canonical values as the native protocol.
use crate::{
    error::{Fault, Result},
    schema::{Cell, Kind, Row},
    sql::Field,
};
use Kind::*;
use bytes::{BufMut, BytesMut};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use pgwire::messages::data::{DataRow, FieldDescription, RowDescription};
use postgres_types::{FromSql, ToSql, Type};
use rust_decimal::Decimal;

pub(super) fn pg_type(kind: Kind) -> Type {
    match kind {
        Text => Type::TEXT,
        TextArray => Type::TEXT_ARRAY,
        SmallintArray => Type::INT2_ARRAY,
        Boolean => Type::BOOL,
        Smallint => Type::INT2,
        Integer => Type::INT4,
        Bigint => Type::INT8,
        Real => Type::FLOAT4,
        Double => Type::FLOAT8,
        Numeric => Type::NUMERIC,
        Jsonb => Type::JSONB,
        Uuid => Type::UUID,
        Date => Type::DATE,
        Timestamp => Type::TIMESTAMP,
        Timestamptz => Type::TIMESTAMPTZ,
        Bytea => Type::BYTEA,
    }
}
fn width(kind: Kind) -> i16 {
    match kind {
        Boolean => 1,
        Smallint => 2,
        Integer | Real | Date => 4,
        Bigint | Double | Timestamp | Timestamptz => 8,
        Uuid => 16,
        _ => -1,
    }
}
pub(super) fn input_type(oid: u32) -> Result<Option<Kind>> {
    Ok(match oid {
        0 | 705 => None,
        1009 => Some(TextArray),
        1005 => Some(SmallintArray),
        25 | 1042 | 1043 | 19 => Some(Text),
        16 => Some(Boolean),
        21 => Some(Smallint),
        23 => Some(Integer),
        20 => Some(Bigint),
        700 => Some(Real),
        701 => Some(Double),
        1700 => Some(Numeric),
        3802 | 114 => Some(Jsonb),
        2950 => Some(Uuid),
        1082 => Some(Date),
        1114 => Some(Timestamp),
        1184 => Some(Timestamptz),
        17 => Some(Bytea),
        _ => {
            return Err(Fault::unsupported(format!(
                "unsupported PostgreSQL parameter type OID {oid}"
            )));
        }
    })
}
pub(super) fn formats(codes: &[i16], count: usize) -> Result<Vec<i16>> {
    if codes.iter().any(|code| !matches!(code, 0 | 1)) {
        return Err(Fault::new("08P01", "invalid field format"));
    }
    match codes {
        [] => Ok(vec![0; count]),
        [one] => Ok(vec![*one; count]),
        values if values.len() == count => Ok(values.to_vec()),
        _ => Err(Fault::new("08P01", "format count mismatch")),
    }
}
pub(super) fn describe(fields: &[Field], formats: &[i16]) -> RowDescription {
    RowDescription::new(
        fields
            .iter()
            .enumerate()
            .map(|(i, f)| {
                FieldDescription::new(
                    f.name.clone(),
                    0,
                    0,
                    pg_type(f.kind).oid(),
                    width(f.kind),
                    -1,
                    formats.get(i).copied().unwrap_or(0),
                )
            })
            .collect(),
    )
}
fn bad() -> Fault {
    Fault::new("22P03", "invalid binary field")
}
pub(super) fn decode(kind: Kind, raw: Option<&[u8]>, binary: bool, oid: u32) -> Result<Cell> {
    let Some(data) = raw else { return Ok(None) };
    if !binary || kind == Text || oid == 114 {
        let text = std::str::from_utf8(data).map_err(|_| Fault::new("22021", "invalid UTF-8"))?;
        return Ok(Some(kind.canonical(text)?));
    }
    let ty = pg_type(kind);
    let width = width(kind);
    if width > 0 && data.len() != width as usize {
        return Err(bad());
    }
    macro_rules! from {
        ($ty:ty) => {
            <$ty>::from_sql(&ty, data).map_err(|_| bad())?
        };
    }
    let value = match kind {
        Smallint => from!(i16).to_string(),
        Integer => from!(i32).to_string(),
        Bigint => from!(i64).to_string(),
        Boolean => {
            if data[0] > 1 {
                return Err(bad());
            }
            from!(bool).to_string()
        }
        Double => from!(f64).to_string(),
        Real => from!(f32).to_string(),
        Numeric => {
            if data.len() < 8
                || data.len() > 40
                || data.len() != 8 + usize::from(u16::from_be_bytes([data[0], data[1]])) * 2
            {
                return Err(bad());
            }
            if u16::from_be_bytes([data[6], data[7]]) > 28
                || !matches!(&data[4..6], [0, 0] | [64, 0])
            {
                return Err(bad());
            }
            from!(Decimal).normalize().to_string()
        }
        Uuid => from!(uuid::Uuid).to_string(),
        Date => from!(NaiveDate).to_string(),
        Timestamp => from!(NaiveDateTime)
            .format("%Y-%m-%d %H:%M:%S%.6f")
            .to_string(),
        Timestamptz => from!(DateTime<Utc>).to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        Jsonb => from!(serde_json::Value).to_string(),
        Bytea => format!("\\x{}", hex::encode(data)),
        Text => unreachable!(),
        SmallintArray => serde_json::to_string(&from!(Vec<Option<i16>>)).map_err(|_| bad())?,
        TextArray => serde_json::to_string(&from!(Vec<Option<String>>)).map_err(|_| bad())?,
    };
    Ok(Some(kind.canonical(&value)?))
}
pub(super) fn text(kind: Kind, s: &str) -> String {
    match kind {
        Boolean => {
            if s == "true" {
                "t".into()
            } else {
                "f".into()
            }
        }
        TextArray | SmallintArray => crate::schema::array_literal(
            &crate::schema::text_array(s).expect("canonical text array"),
        ),
        Timestamptz => s.replace('T', " ").replace('Z', "+00"),
        _ => s.to_owned(),
    }
}
pub(super) fn encode(out: &mut BytesMut, kind: Kind, val: &Cell, binary: bool) -> Result<()> {
    let Some(s) = val else {
        out.put_i32(-1);
        return Ok(());
    };
    let pos = out.len();
    out.put_i32(0);
    if binary {
        let ty = pg_type(kind);
        macro_rules! put {
            ($v:expr) => {{
                $v.to_sql(&ty, out).map_err(|_| bad())?;
            }};
        }
        macro_rules! number {
            ($t:ty) => {
                put!(s.parse::<$t>().map_err(|_| bad())?)
            };
        }
        match kind {
            SmallintArray => put!(crate::schema::smallint_array(s)?),
            TextArray => put!(crate::schema::text_array(s)?),
            Smallint => number!(i16),
            Integer => number!(i32),
            Bigint => number!(i64),
            Real => number!(f32),
            Double => number!(f64),
            Boolean => number!(bool),
            Numeric => number!(Decimal),
            Uuid => number!(uuid::Uuid),
            Date => number!(NaiveDate),
            Timestamp => {
                put!(NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").map_err(|_| bad())?)
            }
            Timestamptz => number!(DateTime<Utc>),
            Jsonb => {
                out.put_u8(1);
                out.extend_from_slice(s.as_bytes());
            }
            Bytea => out.extend_from_slice(
                &hex::decode(s.strip_prefix("\\x").ok_or_else(bad)?).map_err(|_| bad())?,
            ),
            Text => out.extend_from_slice(s.as_bytes()),
        }
    } else {
        out.extend_from_slice(text(kind, s).as_bytes())
    }
    let n = i32::try_from(out.len() - pos - 4).map_err(|_| Fault::too_large())?;
    out[pos..pos + 4].copy_from_slice(&n.to_be_bytes());
    Ok(())
}
pub(super) fn data(fields: &[Field], row: &Row, formats: &[i16]) -> Result<DataRow> {
    if fields.len() != row.len() {
        return Err(Fault::internal());
    }
    let mut out = BytesMut::new();
    for (i, (f, v)) in fields.iter().zip(row).enumerate() {
        encode(&mut out, f.kind, v, formats.get(i) == Some(&1))?;
    }
    Ok(DataRow::new(out, row.len() as i16))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_and_binary_round_trips() {
        for (kind, raw) in [
            (Text, "☕"),
            (SmallintArray, "{-31000,0,NULL,74}"),
            (TextArray, r#"{a,"b,c",NULL,"NULL","\\","☕"}"#),
            (Smallint, "-32768"),
            (Integer, "10001"),
            (Bigint, "9223372036854775807"),
            (Boolean, "true"),
            (Real, "1.25"),
            (Double, "-0.01"),
            (Numeric, "-123456789.1256"),
            (Jsonb, r#"{"x":true}"#),
            (Uuid, "c090d5b1-ef6f-4eef-981f-21e8fbf49144"),
            (Date, "2024-02-29"),
            (Timestamp, "2024-10-28 12:00:00"),
            (Timestamptz, "2024-10-28T22:30:10.421-07:00"),
            (Bytea, "\\xdeadbeef"),
        ] {
            for binary in [true, false] {
                let v = Some(kind.canonical(raw).unwrap());
                let mut buf = BytesMut::new();
                encode(&mut buf, kind, &v, binary).unwrap();
                assert_eq!(
                    decode(kind, Some(&buf[4..]), binary, pg_type(kind).oid()).unwrap(),
                    v
                );
            }
        }
    }
}
