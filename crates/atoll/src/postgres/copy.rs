//! Atomic COPY. PostgreSQL can split a field, a CSV quote or a binary length
//! across CopyData packets. Parse a bounded payload before proposing any row.
use super::types;
use crate::{
    error::{Fault, Result},
    schema::{MAX_COMMAND, MAX_ROWS, Row},
    sql::{CopyFormat, CopyPlan},
};
use bytes::{Buf, BufMut, Bytes, BytesMut};
use std::sync::Arc;

const MAGIC: &[u8] = b"PGCOPY\n\xff\r\n\0";
fn malformed() -> Fault {
    Fault::new("22P04", "malformed or incomplete COPY data")
}
pub(super) fn rows(plan: &CopyPlan, data: &[u8]) -> Result<Vec<Arc<Row>>> {
    if data.len() > MAX_COMMAND {
        return Err(Fault::too_large());
    }
    if plan.format == CopyFormat::Binary {
        binary(plan, data)
    } else {
        delimited(plan, data)
    }
}
fn binary(plan: &CopyPlan, mut src: &[u8]) -> Result<Vec<Arc<Row>>> {
    if src.len() < 19 || !src.starts_with(MAGIC) {
        return Err(malformed());
    }
    src.advance(MAGIC.len());
    if src.get_u32() & 0xffff0000 != 0 {
        return Err(Fault::unsupported("binary COPY flags"));
    }
    let skip = src.get_u32() as usize;
    if src.len() < skip {
        return Err(malformed());
    }
    src.advance(skip);
    let mut rows = Vec::new();
    while src.len() >= 2 {
        let fields = src.get_i16();
        if fields == -1 && src.is_empty() {
            return Ok(rows);
        }
        if fields as usize != plan.columns.len() {
            return Err(malformed());
        }
        let mut row = plan.table.defaults();
        for &i in &plan.columns {
            if src.len() < 4 {
                return Err(malformed());
            }
            let n = src.get_i32();
            if n == -1 {
                row[i] = None;
                continue;
            }
            if n < 0 || n as usize > src.len() {
                return Err(malformed());
            }
            let kind = plan.table.columns[i].kind;
            row[i] = types::decode(
                kind,
                Some(&src[..n as usize]),
                true,
                types::pg_type(kind).oid(),
            )?;
            src.advance(n as usize);
        }
        if rows.len() >= MAX_ROWS {
            return Err(Fault::too_large());
        }
        rows.push(Arc::new(row));
    }
    // The wire reader only calls this function after explicit CopyDone.
    // pgx sends complete tuples followed directly by CopyDone, while libpq
    // can also send the binary file trailer. Never accept a partial field,
    // partial count or trailing bytes after the file trailer.
    if src.is_empty() {
        Ok(rows)
    } else {
        Err(malformed())
    }
}
fn unescape(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        if c != b'\\' {
            out.push(c);
            continue;
        }
        let c = *bytes.get(i).ok_or_else(malformed)?;
        i += 1;
        let decoded = match c {
            b'b' => 8,
            b'f' => 12,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 11,
            b'0'..=b'7' | b'x' => {
                let hex = c == b'x';
                let radix = if hex { 16 } else { 8 };
                let mut value = if hex { 0 } else { u32::from(c - b'0') };
                let start = i;
                while i < start + 2
                    && let Some(d) = bytes.get(i).and_then(|b| char::from(*b).to_digit(radix))
                {
                    i += 1;
                    value = value * radix + d;
                }
                if hex && i == start {
                    return Err(malformed());
                }
                value as u8
            }
            other => other,
        };
        out.push(decoded)
    }
    Ok(out)
}
fn delimited(plan: &CopyPlan, data: &[u8]) -> Result<Vec<Arc<Row>>> {
    let csv = plan.format == CopyFormat::Csv;
    let mut rows = Vec::new();
    let mut i = 0;
    let mut header = plan.header;
    while i < data.len() {
        let mut row = plan.table.defaults();
        let mut column = 0;
        if !csv && data[i..].starts_with(b"\\.") && matches!(&data[i + 2..], b"" | b"\n" | b"\r\n")
        {
            break;
        }
        loop {
            let index = *plan.columns.get(column).ok_or_else(malformed)?;
            column += 1;
            let quoted = csv && data.get(i) == Some(&b'"');
            let mut field = vec![];
            if quoted {
                i += 1;
                loop {
                    let c = *data.get(i).ok_or_else(malformed)?;
                    i += 1;
                    if c == b'"' {
                        if data.get(i) != Some(&b'"') {
                            break;
                        }
                        i += 1;
                    }
                    field.push(c)
                }
            } else {
                while let Some(&c) = data.get(i) {
                    if c == plan.delimiter || matches!(c, b'\n' | b'\r') {
                        break;
                    }
                    if csv && c == b'"' {
                        return Err(malformed());
                    }
                    i += 1;
                    field.push(c);
                    if !csv && c == b'\\' {
                        field.push(*data.get(i).ok_or_else(malformed)?);
                        i += 1;
                    }
                }
            }
            if !header {
                row[index] = if !quoted && field == plan.null.as_bytes() {
                    None
                } else {
                    if !csv {
                        field = unescape(&field)?
                    }
                    types::decode(plan.table.columns[index].kind, Some(&field), false, 0)?
                };
            }
            if data.get(i) == Some(&plan.delimiter) {
                i += 1;
                continue;
            }
            match data.get(i) {
                Some(b'\r') => {
                    i += 1;
                    if data.get(i) == Some(&b'\n') {
                        i += 1;
                    }
                }
                Some(b'\n') => i += 1,
                None => {}
                _ => return Err(malformed()),
            }
            if column != plan.columns.len() {
                return Err(malformed());
            }
            break;
        }
        if header {
            header = false;
            continue;
        }
        if rows.len() >= MAX_ROWS {
            return Err(Fault::too_large());
        }
        rows.push(Arc::new(row));
    }
    if header {
        return Err(malformed());
    }
    Ok(rows)
}
fn escaped(buf: &mut BytesMut, plan: &CopyPlan, value: &str) {
    if plan.format == CopyFormat::Csv {
        let quoted = value == plan.null
            || value == "\\."
            || value
                .bytes()
                .any(|b| b == plan.delimiter || matches!(b, b'"' | b'\r' | b'\n'));
        if quoted {
            buf.put_u8(b'"')
        }
        for b in value.bytes() {
            if b == b'"' {
                buf.put_u8(b'"')
            }
            buf.put_u8(b);
        }
        if quoted {
            buf.put_u8(b'"')
        }
    } else {
        for b in value.bytes() {
            match b {
                b'\n' => buf.extend_from_slice(b"\\n"),
                b'\r' => buf.extend_from_slice(b"\\r"),
                b'\t' => buf.extend_from_slice(b"\\t"),
                b if b == plan.delimiter || b == b'\\' => {
                    buf.put_u8(b'\\');
                    buf.put_u8(b);
                }
                _ => buf.put_u8(b),
            }
        }
    }
}
pub(super) fn header(plan: &CopyPlan) -> Option<Bytes> {
    let mut buf = BytesMut::new();
    if plan.format == CopyFormat::Binary {
        buf.extend_from_slice(MAGIC);
        buf.put_u64(0);
    } else if plan.header {
        for (j, &i) in plan.columns.iter().enumerate() {
            if j > 0 {
                buf.put_u8(plan.delimiter)
            }
            escaped(&mut buf, plan, &plan.table.columns[i].name);
        }
        buf.put_u8(b'\n');
    } else {
        return None;
    }
    Some(buf.freeze())
}
pub(super) fn record(plan: &CopyPlan, row: &Row) -> Result<Bytes> {
    let mut buf = BytesMut::new();
    let binary = plan.format == CopyFormat::Binary;
    if row.len() != plan.columns.len() {
        return Err(Fault::internal());
    }
    if binary {
        buf.put_i16(row.len() as i16);
    }
    for (j, (&i, val)) in plan.columns.iter().zip(row).enumerate() {
        let kind = plan.table.columns[i].kind;
        if binary {
            types::encode(&mut buf, kind, val, true)?;
            continue;
        }
        if j > 0 {
            buf.put_u8(plan.delimiter)
        }
        if let Some(s) = val {
            escaped(&mut buf, plan, &types::text(kind, s))
        } else {
            buf.extend_from_slice(plan.null.as_bytes())
        }
    }
    if !binary {
        buf.put_u8(b'\n')
    }
    Ok(buf.freeze())
}
