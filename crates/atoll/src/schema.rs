//! Canonical types and key encoding shared by every ingress and the replicated state machine.
use crate::error::{Fault, Result};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};
use std::str::FromStr;
use uuid::Uuid;

pub type Cell = Option<String>;
pub type Row = Vec<Cell>;
pub type Key = Vec<u8>;
pub const MAX_ROWS: usize = 65_536;
pub const MAX_COMMAND: usize = 8 * 1024 * 1024;
pub const MAX_VALUE: usize = 1024 * 1024;
pub const MAX_RESULT: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Smallint,
    Integer,
    Bigint,
    Boolean,
    Real,
    Double,
    Numeric,
    Jsonb,
    Uuid,
    Date,
    Timestamp,
    Timestamptz,
    Bytea,
    TextArray,
    SmallintArray,
}
impl Kind {
    pub fn canonical(self, raw: &str) -> Result<String> {
        if raw.len() > MAX_VALUE || raw.contains('\0') {
            return Err(Fault::invalid("invalid or oversized field"));
        }
        let bad = || Fault::new("22P02", format!("invalid input for {self:?}"));
        Ok(match self {
            Self::Text => raw.to_owned(),
            Self::TextArray => serde_json::to_string(&text_array(raw)?).map_err(|_| bad())?,
            Self::SmallintArray => {
                let values = smallint_array(raw)?
                    .into_iter()
                    .map(|v| v.map(|n| n.to_string()))
                    .collect::<Vec<_>>();
                serde_json::to_string(&values).map_err(|_| bad())?
            }
            Self::Smallint => raw.parse::<i16>().map_err(|_| bad())?.to_string(),
            Self::Integer => raw.parse::<i32>().map_err(|_| bad())?.to_string(),
            Self::Bigint => raw.parse::<i64>().map_err(|_| bad())?.to_string(),
            Self::Boolean => match raw.to_ascii_lowercase().as_str() {
                "1" | "t" | "true" | "yes" | "on" => "true".into(),
                "0" | "f" | "false" | "no" | "off" => "false".into(),
                _ => return Err(bad()),
            },
            Self::Double | Self::Real => {
                let x = if self == Self::Real {
                    raw.parse::<f32>().map_err(|_| bad())? as f64
                } else {
                    raw.parse::<f64>().map_err(|_| bad())?
                };
                if !x.is_finite() {
                    return Err(bad());
                }
                if x == 0. {
                    "0".into()
                } else if self == Self::Real {
                    (x as f32).to_string()
                } else {
                    x.to_string()
                }
            }
            Self::Numeric => Decimal::from_str_exact(raw)
                .map_err(|_| bad())?
                .normalize()
                .to_string(),
            Self::Jsonb => serde_json::from_str::<Value>(raw)
                .map_err(|_| bad())?
                .to_string(),
            Self::Uuid => Uuid::parse_str(raw).map_err(|_| bad())?.to_string(),
            Self::Date => NaiveDate::from_str(raw).map_err(|_| bad())?.to_string(),
            Self::Timestamp => {
                NaiveDateTime::parse_from_str(&raw.replace('T', " "), "%Y-%m-%d %H:%M:%S%.f")
                    .map_err(|_| bad())?
                    .format("%Y-%m-%d %H:%M:%S%.6f")
                    .to_string()
            }
            Self::Timestamptz => DateTime::parse_from_rfc3339(raw)
                .or_else(|_| DateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S%.f%#z"))
                .map_err(|_| bad())?
                .with_timezone(&Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            Self::Bytea => {
                let hex = raw.strip_prefix("\\x").ok_or_else(bad)?;
                if !hex.len().is_multiple_of(2) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(bad());
                }
                raw.to_ascii_lowercase()
            }
        })
    }
    pub fn from_json(self, val: &Value) -> Result<Cell> {
        if val.is_null() {
            return Ok(None);
        }
        if matches!(self, Self::Jsonb | Self::TextArray | Self::SmallintArray) {
            return self.canonical(&val.to_string()).map(Some);
        }
        if let Some(s) = val.as_str() {
            return self.canonical(s).map(Some);
        }
        if val.is_boolean() || val.is_number() {
            return self.canonical(&val.to_string()).map(Some);
        }
        Err(Fault::invalid("nested values require jsonb"))
    }
    pub fn json(self, val: &Cell) -> Value {
        let Some(s) = val else { return Value::Null };
        match self {
            Self::Smallint
            | Self::Integer
            | Self::Real
            | Self::Double
            | Self::Boolean
            | Self::Jsonb
            | Self::TextArray => {
                serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.clone()))
            }
            Self::SmallintArray => smallint_array(s)
                .map(|v| serde_json::json!(v))
                .unwrap_or(Value::Null),
            // Preserve 64-bit IDs and exact decimal values in JavaScript.
            Self::Bigint
            | Self::Numeric
            | Self::Text
            | Self::Date
            | Self::Timestamp
            | Self::Timestamptz
            | Self::Uuid
            | Self::Bytea => Value::String(s.clone()),
        }
    }
    pub fn compare(self, a: &str, b: &str) -> Ordering {
        match self {
            Self::Smallint | Self::Integer | Self::Bigint => {
                a.parse::<i64>().ok().cmp(&b.parse::<i64>().ok())
            }
            Self::Numeric => a.parse::<Decimal>().ok().cmp(&b.parse::<Decimal>().ok()),
            Self::Real | Self::Double => a
                .parse::<f64>()
                .ok()
                .partial_cmp(&b.parse::<f64>().ok())
                .unwrap_or(Ordering::Equal),
            _ => a.cmp(b),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(default)]
    pub nullable: bool,
    #[serde(default)]
    pub default: Cell,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exclusion {
    pub field: String,
    pub equals: String,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub regions: Vec<String>,
    #[serde(default)]
    pub peers: Vec<u64>,
}
fn one() -> u16 {
    1
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub name: String,
    pub columns: Vec<Column>,
    pub primary_key: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<Exclusion>,
    #[serde(default = "one")]
    pub shards: u16,
    #[serde(default)]
    pub shard_by: Option<String>,
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name
            .bytes()
            .enumerate()
            .all(|(i, c)| c.is_ascii_lowercase() || c == b'_' || (i > 0 && c.is_ascii_digit()))
}
impl Table {
    pub fn validate(&self) -> Result<()> {
        if !valid_name(&self.name)
            || self.name.starts_with("pg_")
            || self.name.starts_with("atoll_")
            || self.columns.is_empty()
            || self.columns.len() > 256
        {
            return Err(Fault::invalid(
                "expected a lowercase table name and 1 to 256 columns",
            ));
        }
        let mut names = HashSet::new();
        for c in &self.columns {
            if !valid_name(&c.name) || !names.insert(&c.name) {
                return Err(Fault::invalid("invalid or duplicate column name"));
            }
            if let Some(x) = &c.default
                && c.kind.canonical(x)? != *x
            {
                return Err(Fault::invalid("default must be canonical"));
            }
        }
        if self.primary_key.is_empty()
            || self.primary_key.len() > 16
            || self.primary_key.iter().collect::<BTreeSet<_>>().len() != self.primary_key.len()
        {
            return Err(Fault::invalid(
                "a unique list of 1 to 16 primary key columns is required",
            ));
        }
        for name in &self.primary_key {
            let column = &self.columns[self.index(name)?];
            if column.nullable
                || matches!(
                    column.kind,
                    Kind::Jsonb | Kind::TextArray | Kind::SmallintArray | Kind::Real | Kind::Double
                )
            {
                return Err(Fault::invalid(
                    "key columns must be non-null and have exact values",
                ));
            }
        }
        if !(1..=64).contains(&self.shards)
            || self.shards > 1 && self.shard_by.is_none()
            || self
                .shard_by
                .as_ref()
                .is_some_and(|n| !self.primary_key.contains(n))
        {
            return Err(Fault::invalid(
                "shard_by must name a key column and shards must be 1..64",
            ));
        }
        for rule in &self.exclude {
            if !self.primary_key.contains(&rule.field) {
                return Err(Fault::invalid(
                    "placement fields must be in the primary key",
                ));
            }
            if self.columns[self.index(&rule.field)?]
                .kind
                .canonical(&rule.equals)?
                != rule.equals
            {
                return Err(Fault::invalid("rule value must be canonical"));
            }
        }
        Ok(())
    }
    pub fn index(&self, name: &str) -> Result<usize> {
        self.columns
            .iter()
            .position(|c| c.name == name)
            .ok_or_else(|| Fault::new("42703", format!("unknown column {name}")))
    }
    pub fn defaults(&self) -> Row {
        self.columns.iter().map(|c| c.default.clone()).collect()
    }
    pub fn validate_row(&self, row: &Row, only_key: bool) -> Result<()> {
        if row.len() != self.columns.len() {
            return Err(Fault::invalid("wrong number of columns"));
        }
        for (column, val) in self.columns.iter().zip(row) {
            let key = self.primary_key.contains(&column.name);
            if only_key && !key {
                if val.is_some() {
                    return Err(Fault::invalid("delete and lookup accept only key columns"));
                }
                continue;
            }
            match val {
                None if !column.nullable => {
                    return Err(Fault::new(
                        "23502",
                        format!("{} cannot be null", column.name),
                    ));
                }
                Some(v) if column.kind == Kind::Text => {
                    if v.len() > MAX_VALUE || v.contains('\0') {
                        return Err(Fault::invalid("invalid text field"));
                    }
                }
                Some(v) if column.kind.canonical(v)? != *v => {
                    return Err(Fault::invalid("noncanonical value"));
                }
                _ => {}
            }
        }
        Ok(())
    }
    pub fn json_row(&self, value: &Value, only_key: bool) -> Result<Row> {
        let obj = value
            .as_object()
            .ok_or_else(|| Fault::invalid("expected a JSON object"))?;
        let mut row = if only_key {
            vec![None; self.columns.len()]
        } else {
            self.defaults()
        };
        for (name, val) in obj {
            let i = self.index(name)?;
            row[i] = self.columns[i].kind.from_json(val)?;
        }
        self.validate_row(&row, only_key)?;
        Ok(row)
    }
    pub fn json(&self, row: &Row) -> Value {
        Value::Object(
            self.columns
                .iter()
                .zip(row)
                .map(|(c, v)| (c.name.clone(), c.kind.json(v)))
                .collect(),
        )
    }
    pub fn just_key(&self, row: &Row) -> Row {
        self.columns
            .iter()
            .zip(row)
            .map(|(c, v)| {
                if self.primary_key.contains(&c.name) {
                    v.clone()
                } else {
                    None
                }
            })
            .collect()
    }
    pub fn key(&self, row: &Row) -> Result<Key> {
        let mut bytes = Vec::with_capacity(32);
        for name in &self.primary_key {
            let v = row
                .get(self.index(name)?)
                .and_then(|v| v.as_ref())
                .ok_or_else(|| Fault::new("23502", "missing primary key"))?;
            if bytes.len() + v.len() + 4 > 4096 {
                return Err(Fault::invalid("primary key exceeds 4096 bytes"));
            }
            bytes.extend_from_slice(&(v.len() as u32).to_be_bytes());
            bytes.extend_from_slice(v.as_bytes());
        }
        Ok(bytes)
    }
}

/// Canonical representation for a one-dimensional, nullable text array. The
/// native protocol uses JSON arrays. PostgreSQL additionally accepts literals.
pub fn smallint_array(raw: &str) -> Result<Vec<Option<i16>>> {
    if raw.starts_with('[')
        && let Ok(values) = serde_json::from_str::<Vec<Option<i16>>>(raw)
    {
        return Ok(values);
    }
    text_array(raw)?
        .into_iter()
        .map(|cell| {
            cell.map(|v| {
                v.parse::<i16>()
                    .map_err(|_| Fault::new("22P02", "invalid smallint array"))
            })
            .transpose()
        })
        .collect()
}
pub fn text_array(raw: &str) -> Result<Vec<Cell>> {
    let bad = || Fault::new("22P02", "invalid text array");
    if raw.starts_with('[') {
        let items: Vec<Cell> = serde_json::from_str(raw).map_err(|_| bad())?;
        if items.iter().flatten().any(|s| s.contains('\0')) {
            return Err(bad());
        }
        return Ok(items);
    }
    let body = raw
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .ok_or_else(bad)?;
    if body.is_empty() {
        return Ok(vec![]);
    }
    let mut out = Vec::new();
    let mut input = body.chars().peekable();
    loop {
        let quoted = input.peek() == Some(&'"');
        if quoted {
            input.next();
        }
        let mut item = String::new();
        let mut closed = !quoted;
        while let Some(&c) = input.peek() {
            if !quoted && c == ',' {
                break;
            }
            input.next();
            match c {
                '\\' => item.push(input.next().ok_or_else(bad)?),
                '"' if quoted => {
                    closed = true;
                    break;
                }
                '{' | '}' | '"' if !quoted => return Err(bad()),
                c => item.push(c),
            }
        }
        if !closed || !quoted && item.is_empty() {
            return Err(bad());
        }
        out.push(if !quoted && item.eq_ignore_ascii_case("null") {
            None
        } else {
            Some(item)
        });
        match input.next() {
            None => break,
            Some(',') => {}
            _ => return Err(bad()),
        }
    }
    Ok(out)
}
pub fn array_literal(items: &[Cell]) -> String {
    let mut out = String::from("{");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',')
        }
        if let Some(s) = item {
            out.push('"');
            for c in s.chars() {
                if c == '\\' || c == '"' {
                    out.push('\\')
                }
                out.push(c)
            }
            out.push('"');
        } else {
            out.push_str("NULL")
        }
    }
    out.push('}');
    out
}
