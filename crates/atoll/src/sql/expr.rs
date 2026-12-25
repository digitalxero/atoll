//! Bind names and types before touching any data. Parameters live separately
//! from the parsed expression tree for both text and binary clients.
use super::{Field, ident};
use crate::{
    error::{Fault, Result},
    schema::{Cell, Kind, MAX_VALUE, Row, Table},
};
use Kind::*;
use rust_decimal::Decimal;
use sqlparser::ast::{
    self as ast, BinaryOperator as Bin, Expr, FunctionArg, FunctionArgExpr, FunctionArguments,
    UnaryOperator as Unary, Value,
};
use std::{cmp::Ordering, collections::HashSet, sync::Arc};

pub(super) fn sql_type(dt: &ast::DataType) -> Result<Kind> {
    let lower = dt.to_string().to_lowercase();
    Ok(match lower.strip_prefix("pg_catalog.").unwrap_or(&lower) {
        "text" | "varchar" | "character varying" | "name" | "regtype" | "regclass"
        | "regnamespace" => Text,
        "int2" | "smallint" => Smallint,
        "int4" | "integer" | "int" => Integer,
        "int8" | "bigint" => Bigint,
        "boolean" | "bool" => Boolean,
        "float4" | "real" => Real,
        "double precision" | "float8" | "float" => Double,
        "numeric" | "decimal" => Numeric,
        "jsonb" => Jsonb,
        "uuid" => Uuid,
        "bytea" => Bytea,
        "text[]" => TextArray,
        "int2[]" | "smallint[]" => SmallintArray,
        "date" => Date,
        "timestamp" | "timestamp without time zone" => Timestamp,
        "timestamp with time zone" | "timestamptz" => Timestamptz,
        _ => return Err(Fault::unsupported(format!("unsupported data type {dt}"))),
    })
}
fn numeric(kind: Kind) -> bool {
    matches!(kind, Smallint | Integer | Bigint | Numeric | Real | Double)
}
fn common(a: Kind, b: Kind) -> Result<Kind> {
    if a == b {
        return Ok(a);
    }
    if numeric(a) && numeric(b) {
        for kind in [Double, Real, Numeric, Bigint, Integer, Smallint] {
            if a == kind || b == kind {
                return Ok(kind);
            }
        }
    }
    Err(Fault::new("42804", "incompatible operand types"))
}
#[derive(Clone)]
pub(super) struct Eval<'a> {
    pub relations: std::collections::BTreeMap<String, Vec<Arc<Row>>>,
    pub args: &'a [Cell],
    pub now: String,
    pub user: &'a str,
    pub database: &'a str,
    pub pid: i32,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Term {
    pub kind: Kind,
    pub op: Op,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Op {
    Column(usize),
    Constant(Cell),
    Param(usize),
    Cast(Box<Term>),
    Unary(Unary, Box<Term>),
    Binary(Bin, Box<Term>, Box<Term>),
    Is(Box<Term>, Cell, bool),
    Distinct(Box<Term>, Box<Term>, bool),
    In(Arc<Term>, Vec<Term>, bool),
    Like(Box<Term>, Box<Term>, bool, bool),
    Call(String, Vec<Term>),
    Case(Vec<(Term, Term)>, Box<Term>),
    Aggregate(String, Option<Box<Term>>, bool),
    JoinText(Box<Term>, Box<Term>),
    Subquery(Box<super::subquery::Nested>),
}
impl Term {
    fn new(kind: Kind, op: Op) -> Self {
        Self { kind, op }
    }
    fn value(kind: Kind, value: Cell) -> Self {
        Self {
            kind,
            op: Op::Constant(value),
        }
    }
    pub fn cast(self, kind: Kind) -> Self {
        if self.kind == kind {
            self
        } else {
            Self::new(kind, Op::Cast(Box::new(self)))
        }
    }
    pub fn aggregate(&self) -> bool {
        matches!(self.op, Op::Aggregate(..) | Op::JoinText(..))
            || self.children().iter().any(|t| t.aggregate())
    }
    fn children(&self) -> Vec<&Term> {
        match &self.op {
            Op::Column(_)
            | Op::Constant(_)
            | Op::Param(_)
            | Op::Aggregate(..)
            | Op::JoinText(..)
            | Op::Subquery(_) => vec![],
            Op::Unary(_, v) | Op::Cast(v) | Op::Is(v, ..) => vec![v],
            Op::Binary(_, l, r) | Op::Distinct(l, r, _) | Op::Like(l, r, ..) => vec![l, r],
            Op::In(v, list, _) => std::iter::once(v.as_ref()).chain(list.iter()).collect(),
            Op::Call(_, args) => args.iter().collect(),
            Op::Case(branches, otherwise) => branches
                .iter()
                .flat_map(|(l, r)| [l, r])
                .chain(std::iter::once(otherwise.as_ref()))
                .collect(),
        }
    }
    pub fn grouped(&self, by: &[Term]) -> bool {
        by.contains(self)
            || (!matches!(self.op, Op::Column(_) | Op::Subquery(_))
                && self.children().iter().all(|t| t.grouped(by)))
    }
    pub fn local(&self) -> bool {
        !matches!(
            self.op,
            Op::Column(_) | Op::Aggregate(..) | Op::JoinText(..) | Op::Subquery(_)
        ) && self.children().iter().all(|t| t.local())
    }
    pub fn filters(&self, ctx: &Eval<'_>, out: &mut Vec<(usize, Cell)>) -> Result<()> {
        match &self.op {
            Op::Binary(Bin::And, a, b) => {
                a.filters(ctx, out)?;
                b.filters(ctx, out)?;
            }
            Op::Binary(Bin::Eq, a, b) => {
                for (left, right) in [(a, b), (b, a)] {
                    if let Op::Column(i) = left.op
                        && right.local()
                        && let Some(value) = right.eval(ctx, &[], None)?
                    {
                        out.push((i, Some(value)));
                    }
                }
            }
            Op::Is(v, None, false) => {
                if let Op::Column(i) = v.op {
                    out.push((i, None));
                }
            }
            _ => {}
        }
        Ok(())
    }
    pub fn test(&self, ctx: &Eval<'_>, row: &[Cell]) -> Result<bool> {
        if self.kind != Boolean {
            return Err(Fault::new("42804", "expected a boolean predicate"));
        }
        Ok(self.eval(ctx, row, None)?.as_deref() == Some("true"))
    }
    pub fn eval(&self, ctx: &Eval<'_>, row: &[Cell], group: Option<&[Arc<Row>]>) -> Result<Cell> {
        let eval = |expr: &Term| expr.eval(ctx, row, group);
        let val = match &self.op {
            Op::Subquery(s) => s.evaluate(ctx, row)?,
            Op::Column(i) => row.get(*i).ok_or_else(Fault::internal)?.clone(),
            Op::Constant(v) => v.clone(),
            Op::Param(i) => ctx
                .args
                .get(*i)
                .ok_or_else(|| Fault::new("42P02", "missing parameter"))?
                .clone(),
            Op::Cast(v) => eval(v)?.map(|s| self.kind.canonical(&s)).transpose()?,
            Op::Is(v, want, negated) => boolean((eval(v)? == *want) ^ negated),
            Op::Distinct(l, r, negated) => boolean((eval(l)? != eval(r)?) ^ negated),
            Op::Unary(op, v) => {
                let Some(value) = eval(v)? else {
                    return Ok(None);
                };
                match op {
                    Unary::Not => boolean(value != "true"),
                    Unary::Plus => Some(value),
                    Unary::Minus => Some(self.kind.canonical(&if let Some(s) =
                        value.strip_prefix('-')
                    {
                        s.to_string()
                    } else {
                        format!("-{value}")
                    })?),
                    _ => return Err(Fault::unsupported("unary operator")),
                }
            }
            Op::Binary(op, l, r) => {
                let left = eval(l)?;
                if (*op == Bin::And && left.as_deref() == Some("false"))
                    || (*op == Bin::Or && left.as_deref() == Some("true"))
                {
                    return Ok(left);
                }
                binary(op, l.kind, left, eval(r)?)?
            }
            Op::In(v, list, negated) => {
                let Some(value) = eval(v)? else {
                    return Ok(None);
                };
                let mut unknown = false;
                for item in list {
                    match eval(item)? {
                        Some(s) if value == s => return Ok(boolean(!negated)),
                        None => unknown = true,
                        _ => {}
                    }
                }
                if unknown { None } else { boolean(*negated) }
            }
            Op::Like(v, pattern, insensitive, negated) => {
                if let (Some(value), Some(pattern)) = (eval(v)?, eval(pattern)?) {
                    let yes = if *insensitive {
                        like(&value.to_lowercase(), &pattern.to_lowercase())?
                    } else {
                        like(&value, &pattern)?
                    };
                    boolean(yes ^ negated)
                } else {
                    None
                }
            }
            Op::Case(branches, otherwise) => {
                for (condition, value) in branches {
                    if eval(condition)?.as_deref() == Some("true") {
                        return eval(value);
                    }
                }
                eval(otherwise)?
            }
            Op::Call(name, args) => {
                if name == "coalesce" {
                    for arg in args {
                        let value = eval(arg)?;
                        if value.is_some() {
                            return Ok(value);
                        }
                    }
                    return Ok(None);
                }
                let args = args.iter().map(eval).collect::<Result<Vec<_>>>()?;
                builtin(name, &args, ctx)?
            }
            Op::JoinText(value, delimiter) => {
                let rows =
                    group.ok_or_else(|| Fault::new("42803", "aggregate requires a group"))?;
                let mut text = None::<String>;
                for row in rows {
                    if let Some(item) = value.eval(ctx, row, None)? {
                        if let Some(out) = &mut text {
                            if let Some(sep) = delimiter.eval(ctx, row, None)? {
                                out.push_str(&sep)
                            }
                            out.push_str(&item);
                            if out.len() > MAX_VALUE {
                                return Err(Fault::too_large());
                            }
                        } else {
                            text = Some(item)
                        }
                    }
                }
                text
            }
            Op::Aggregate(name, expr, distinct) => {
                let rows =
                    group.ok_or_else(|| Fault::new("42803", "aggregate requires a group"))?;
                let mut unique = HashSet::new();
                let mut count = 0usize;
                let mut total = Decimal::ZERO;
                let mut float = 0.0;
                let mut best: Option<String> = None;
                for r in rows {
                    if let Some(expr) = expr {
                        let Some(v) = expr.eval(ctx, r, None)? else {
                            continue;
                        };
                        if *distinct && !unique.insert(v.clone()) {
                            continue;
                        }
                        match name.as_str() {
                            "min" | "max" => {
                                let order = if name == "min" {
                                    Ordering::Less
                                } else {
                                    Ordering::Greater
                                };
                                if best
                                    .as_ref()
                                    .is_none_or(|b| expr.kind.compare(&v, b) == order)
                                {
                                    best = Some(v)
                                }
                            }
                            "avg" | "sum" if matches!(self.kind, Real | Double) => {
                                float += parse_f64(&v)?
                            }
                            "avg" | "sum" => {
                                total = total.checked_add(decimal(&v)?).ok_or_else(overflow)?
                            }
                            _ => {}
                        }
                    }
                    count += 1;
                }
                match name.as_str() {
                    "count" => Some(count.to_string()),
                    "min" | "max" => best,
                    _ if count == 0 => None,
                    _ if matches!(self.kind, Real | Double) => {
                        if name == "avg" {
                            float /= count as f64
                        }
                        Some(self.kind.canonical(&float.to_string())?)
                    }
                    _ => {
                        if name == "avg" {
                            total = total
                                .checked_div(Decimal::from(count as u64))
                                .ok_or_else(overflow)?;
                        }
                        Some(self.kind.canonical(&total.normalize().to_string())?)
                    }
                }
            }
        };
        if val.as_ref().is_some_and(|s| s.len() > MAX_VALUE) {
            return Err(Fault::too_large());
        }
        Ok(val)
    }
}
fn boolean(v: bool) -> Cell {
    Some(v.to_string())
}
fn overflow() -> Fault {
    Fault::new("22003", "numeric value out of range")
}
fn decimal(s: &str) -> Result<Decimal> {
    Decimal::from_str_exact(s).map_err(|_| overflow())
}
fn parse_f64(s: &str) -> Result<f64> {
    s.parse().map_err(|_| overflow())
}

fn binary(op: &Bin, kind: Kind, left: Cell, right: Cell) -> Result<Cell> {
    if matches!(op, Bin::And | Bin::Or) {
        let short = if *op == Bin::And { "false" } else { "true" };
        if left.as_deref() == Some(short) || right.as_deref() == Some(short) {
            return Ok(Some(short.into()));
        }
        return Ok(if left.is_some() && right.is_some() {
            boolean(*op == Bin::And)
        } else {
            None
        });
    }
    let (Some(l), Some(r)) = (left, right) else {
        return Ok(None);
    };
    let compare = || kind.compare(&l, &r);
    Ok(match op {
        Bin::Eq => boolean(l == r),
        Bin::NotEq => boolean(l != r),
        Bin::Gt => boolean(compare().is_gt()),
        Bin::GtEq => boolean(compare().is_ge()),
        Bin::Lt => boolean(compare().is_lt()),
        Bin::LtEq => boolean(compare().is_le()),
        Bin::StringConcat => Some(l + &r),
        Bin::PGRegexMatch | Bin::PGRegexNotMatch | Bin::PGRegexIMatch | Bin::PGRegexNotIMatch => {
            let regex = regex::RegexBuilder::new(&r)
                .size_limit(128 * 1024)
                .case_insensitive(matches!(op, Bin::PGRegexIMatch | Bin::PGRegexNotIMatch))
                .build()
                .map_err(|_| Fault::new("2201B", "invalid regular expression"))?;
            boolean(regex.is_match(&l) ^ matches!(op, Bin::PGRegexNotMatch | Bin::PGRegexNotIMatch))
        }
        Bin::Arrow | Bin::LongArrow => {
            let data = serde_json::from_str::<serde_json::Value>(&l)
                .map_err(|_| Fault::new("22P02", "invalid JSON"))?;
            let key = if let Some(array) = data.as_array() {
                r.parse::<usize>().ok().and_then(|i| array.get(i))
            } else {
                data.get(&r)
            };
            key.and_then(|v| {
                if matches!(op, Bin::Arrow) {
                    Some(v.to_string())
                } else if v.is_null() {
                    None
                } else {
                    Some(
                        v.as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| v.to_string()),
                    )
                }
            })
        }
        _ => {
            if matches!(op, Bin::Divide | Bin::Modulo) && r == "0" {
                return Err(Fault::new("22012", "division by zero"));
            }
            let value = if matches!(kind, Real | Double) {
                let (a, b) = (parse_f64(&l)?, parse_f64(&r)?);
                (match op {
                    Bin::Plus => a + b,
                    Bin::Minus => a - b,
                    Bin::Multiply => a * b,
                    Bin::Divide => a / b,
                    Bin::Modulo => a % b,
                    _ => return Err(Fault::internal()),
                })
                .to_string()
            } else {
                let (a, b) = (decimal(&l)?, decimal(&r)?);
                let v = match op {
                    Bin::Plus => a.checked_add(b),
                    Bin::Minus => a.checked_sub(b),
                    Bin::Multiply => a.checked_mul(b),
                    Bin::Divide => a.checked_div(b),
                    Bin::Modulo => a.checked_rem(b),
                    _ => return Err(Fault::internal()),
                }
                .ok_or_else(overflow)?;
                if kind == Numeric {
                    v.normalize().to_string()
                } else {
                    v.trunc().to_string()
                }
            };
            Some(kind.canonical(&value)?)
        }
    })
}
fn builtin(name: &str, args: &[Cell], ctx: &Eval<'_>) -> Result<Cell> {
    let first = || args.first().and_then(|v| v.as_deref());
    Ok(match name {
        "version" => Some(format!(
            "Atoll {} (PostgreSQL wire protocol)",
            env!("CARGO_PKG_VERSION")
        )),
        "array_record_value" | "array_record_number" => {
            let field = if name == "array_record_value" {
                "x"
            } else {
                "n"
            };
            if let Some(input) = first() {
                let record = serde_json::from_str::<serde_json::Value>(input)
                    .map_err(|_| Fault::internal())?;
                match record.get(field) {
                    Some(serde_json::Value::Null) => None,
                    Some(n) if n.is_i64() => Some(n.to_string()),
                    _ => return Err(Fault::new("42804", "expected expanded array record")),
                }
            } else {
                None
            }
        }
        "current_database" | "current_catalog" => Some(ctx.database.into()),
        "current_setting" => {
            let Some(key) = first() else { return Ok(None) };
            let value = ctx
                .relations
                .get("pg_settings")
                .into_iter()
                .flatten()
                .find(|row| row[0].as_ref().is_some_and(|n| n.eq_ignore_ascii_case(key)))
                .and_then(|row| row[1].clone());
            if value.is_none() && args.get(1).and_then(|v| v.as_deref()) != Some("true") {
                return Err(Fault::new("42704", "unrecognized configuration parameter"));
            }
            value
        }
        "pg_type_is_visible" => first()
            .and_then(|id| id.parse().ok())
            .and_then(super::catalog::format_type)
            .and_then(|_| boolean(true)),
        "pg_size_pretty" => first()
            .map(|v| {
                v.parse::<i64>()
                    .map(super::catalog::pretty)
                    .map_err(|_| Fault::invalid("expected byte count"))
            })
            .transpose()?,
        "pg_database_size"
        | "pg_relation_size"
        | "pg_table_size"
        | "pg_total_relation_size"
        | "pg_indexes_size" => {
            let Some(id) = first() else { return Ok(None) };
            let database = name == "pg_database_size";
            let column = match name {
                "pg_indexes_size" => 3,
                "pg_total_relation_size" => 4,
                _ => 2,
            };
            let key = if database {
                id
            } else {
                id.strip_prefix("public.").unwrap_or(id)
            };
            ctx.relations
                .get("atoll_sizes")
                .into_iter()
                .flatten()
                .find(|row| {
                    (row.len() == 3) == database
                        && (row[0].as_deref() == Some(key) || row[1].as_deref() == Some(key))
                })
                .and_then(|r| r[column].clone())
        }
        "has_database_privilege" => match (first(), args[1].as_deref()) {
            (Some(db), Some(privilege)) => boolean(
                (db == ctx.database || db == "16384") && privilege.eq_ignore_ascii_case("connect"),
            ),
            _ => None,
        },
        "pg_has_role" => match (first(), args[1].as_deref()) {
            (Some(role), Some(p)) => boolean(
                role == ctx.user
                    && matches!(p.to_ascii_lowercase().as_str(), "member" | "usage" | "set"),
            ),
            _ => None,
        },
        "concat_ws" => first().map(|sep| {
            args[1..]
                .iter()
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(sep)
        }),
        "array_cat" => {
            let (Some(a), Some(b)) = (first(), args[1].as_deref()) else {
                return Ok(args[0].clone().or_else(|| args[1].clone()));
            };
            let mut values = crate::schema::text_array(a)?;
            values.extend(crate::schema::text_array(b)?);
            Some(serde_json::to_string(&values).map_err(|_| Fault::internal())?)
        }
        "regclass" => match first() {
            None => None,
            Some(s) if s.parse::<u32>().is_ok() => Some(s.to_owned()),
            Some(s) => {
                let id = match s.strip_prefix("pg_catalog.").unwrap_or(s) {
                    "pg_class" => Some("1259".into()),
                    "pg_attribute" => Some("1249".into()),
                    "pg_type" => Some("1247".into()),
                    _ => ctx
                        .relations
                        .get("atoll_definitions")
                        .into_iter()
                        .flatten()
                        .find(|row| {
                            row[1].as_deref() == Some(s.strip_prefix("public.").unwrap_or(s))
                        })
                        .and_then(|row| row[0].clone()),
                };
                Some(id.ok_or_else(Fault::unknown_table)?)
            }
        },
        "current_user" | "session_user" | "user" => Some(ctx.user.into()),
        "current_schema" => Some("public".into()),
        "format_type" => first()
            .and_then(|n| n.parse().ok())
            .and_then(super::catalog::format_type)
            .map(str::to_owned),
        "pg_get_expr" => args[0].clone(),
        "pg_relation_is_publishable" => boolean(false),
        "array_upper" | "array_length" | "cardinality" => {
            let Some(raw) = first() else { return Ok(None) };
            if name != "cardinality" && args[1].as_deref() != Some("1") {
                return Ok(None);
            }
            let len = crate::schema::text_array(raw)?.len();
            (len > 0 || name == "cardinality").then(|| len.to_string())
        }
        "array_item" => match (first(), args[1].as_deref()) {
            (Some(s), Some(i)) => i
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| crate::schema::text_array(s).ok()?.get(i).cloned())
                .flatten(),
            _ => None,
        },
        // Comments on shared objects, relations and columns are absent.
        "pg_get_statisticsobjdef_columns"
        | "shobj_description"
        | "obj_description"
        | "col_description" => None,
        "pg_encoding_to_char" => match first() {
            Some("6") => Some("UTF8".into()),
            _ => None,
        },
        "array_to_string" => match (first(), args[1].as_deref()) {
            (Some(s), Some(delimiter)) => Some(
                crate::schema::text_array(s)?
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(delimiter),
            ),
            _ => None,
        },
        "array" => Some(serde_json::to_string(args).map_err(|_| Fault::internal())?),
        "any_eq" => {
            if let Some(data) = &args[1] {
                let values = crate::schema::text_array(data)?;
                if args[0].is_some() && values.contains(&args[0]) {
                    boolean(true)
                } else if !values.is_empty()
                    && (args[0].is_none() || values.iter().any(Option::is_none))
                {
                    None
                } else {
                    boolean(false)
                }
            } else {
                None
            }
        }
        "pg_get_userbyid" => match first() {
            Some("10") => Some("atoll".into()),
            Some("11") => Some("reader".into()),
            _ => None,
        },
        "pg_table_is_visible" | "pg_get_indexdef" | "pg_get_constraintdef" => {
            let oid = first();
            let found = ctx
                .relations
                .get("atoll_definitions")
                .and_then(|rows| rows.iter().find(|r| r[0].as_deref() == oid));
            if name == "pg_table_is_visible" {
                found.and_then(|_| boolean(true))
            } else if name == "pg_get_indexdef"
                && args.len() == 3
                && args[1].as_deref() != Some("0")
            {
                args[1]
                    .as_deref()
                    .and_then(|v| v.parse::<u16>().ok())
                    .and_then(|n| found?.get(usize::from(n) + 1)?.clone())
            } else {
                found.and_then(|row| row[1].clone())
            }
        }
        "pg_backend_pid" => Some(ctx.pid.to_string()),
        "pg_is_in_recovery" => boolean(false),
        "now" | "current_timestamp" | "transaction_timestamp" => Some(ctx.now.clone()),
        "current_date" => Some(ctx.now[..10].to_owned()),
        "pg_sleep" => None,
        "concat" => Some(args.iter().flatten().map(|v| v.as_str()).collect()),
        "nullif" => {
            if args[0] == args[1] {
                None
            } else {
                args[0].clone()
            }
        }
        _ if args.iter().any(Option::is_none) => None,
        "upper" => first().map(str::to_uppercase),
        "lower" => first().map(str::to_lowercase),
        "length" | "char_length" => first().map(|s| s.chars().count().to_string()),
        "octet_length" => first().map(|s| s.len().to_string()),
        "abs" => first().map(|s| s.trim_start_matches('-').to_owned()),
        _ => return Err(Fault::unsupported(format!("unsupported function {name}"))),
    })
}
/// Dynamic programming avoids exponential matching on repeated wildcards.
fn like(text: &str, pattern: &str) -> Result<bool> {
    if (text.len() + 1).saturating_mul(pattern.len() + 1) > 8 * 1024 * 1024 {
        return Err(Fault::too_large());
    }
    let chars = text.chars().collect::<Vec<_>>();
    let mut previous = vec![false; chars.len() + 1];
    previous[0] = true;
    let mut escape = false;
    for ch in pattern.chars() {
        if ch == '\\' && !escape {
            escape = true;
            continue;
        }
        if ch == '%' && !escape {
            for i in 1..=chars.len() {
                previous[i] |= previous[i - 1];
            }
        } else {
            for i in (1..=chars.len()).rev() {
                previous[i] = previous[i - 1] && (chars[i - 1] == ch || ch == '_' && !escape);
            }
            previous[0] = false;
        }
        escape = false;
    }
    if escape {
        return Err(Fault::new("22025", "unterminated LIKE escape"));
    }
    Ok(previous[chars.len()])
}

#[derive(Clone, Default)]
pub(super) struct Binder {
    pub params: Vec<Option<Kind>>,
    pub columns: Vec<(String, Field)>,
    pub known: std::collections::BTreeMap<String, Arc<Table>>,
    pub outer: usize,
    pub definitions: bool,
    pub sizes: bool,
}
impl Binder {
    pub fn add(&mut self, t: &Table, alias: &str) {
        self.columns.extend(t.columns.iter().map(|c| {
            (
                alias.into(),
                Field {
                    name: c.name.clone(),
                    kind: c.kind,
                },
            )
        }));
    }
    pub fn column(&self, source: Option<&str>, name: &str) -> Result<Term> {
        let local = self.columns[self.outer..]
            .iter()
            .any(|(relation, c)| source.is_none_or(|s| s == relation) && c.name == name);
        let mut options = self
            .columns
            .iter()
            .enumerate()
            .skip(if local { self.outer } else { 0 })
            .filter(|(_, (relation, c))| source.is_none_or(|s| s == relation) && c.name == name);
        let (index, (_, c)) = options
            .next()
            .ok_or_else(|| Fault::new("42703", format!("unknown column {name}")))?;
        if options.next().is_some() {
            return Err(Fault::new("42702", "ambiguous column reference"));
        }
        Ok(Term::new(c.kind, Op::Column(index)))
    }
    pub fn finish(self) -> Result<Vec<Kind>> {
        self.params
            .into_iter()
            .map(|t| t.ok_or_else(|| Fault::new("42P18", "unresolved parameter type")))
            .collect()
    }
    pub fn project(&mut self, items: &[ast::SelectItem]) -> Result<Vec<(Field, Term)>> {
        let mut out = Vec::new();
        for item in items {
            use ast::SelectItem::*;
            match item {
                Wildcard(options) | QualifiedWildcard(_, options) => {
                    if !options.to_string().trim().is_empty() {
                        return Err(Fault::unsupported("wildcard modifiers"));
                    }
                    let alias = match item {
                        QualifiedWildcard(
                            ast::SelectItemQualifiedWildcardKind::ObjectName(n),
                            _,
                        ) => Some(super::name(n)?),
                        QualifiedWildcard(..) => {
                            return Err(Fault::unsupported("complex wildcard"));
                        }
                        _ => None,
                    };
                    let old = out.len();
                    for (i, (relation, c)) in self.columns.iter().enumerate() {
                        if alias.as_ref().is_none_or(|s| s == relation) {
                            out.push((c.clone(), Term::new(c.kind, Op::Column(i))))
                        }
                    }
                    if out.len() == old {
                        return Err(Fault::new("42P01", "unknown wildcard source"));
                    }
                }
                UnnamedExpr(expr) | ExprWithAlias { expr, .. } => {
                    let term = self.bind(expr, None)?;
                    let name = if let ExprWithAlias { alias, .. } = item {
                        ident(alias)
                    } else {
                        match expr {
                            Expr::Identifier(n) => ident(n),
                            Expr::CompoundIdentifier(ids) => {
                                ident(ids.last().ok_or_else(Fault::internal)?)
                            }
                            Expr::Function(f) => super::name(&f.name)?,
                            _ => "?column?".into(),
                        }
                    };
                    out.push((
                        Field {
                            name,
                            kind: term.kind,
                        },
                        term,
                    ));
                }
            }
        }
        if out.len() > 1024 {
            return Err(Fault::too_large());
        }
        Ok(out)
    }
    pub fn predicate(&mut self, expr: Option<&Expr>) -> Result<Option<Term>> {
        expr.map(|e| {
            let bound = self.bind(e, Some(Boolean))?;
            if bound.kind != Boolean {
                return Err(Fault::new("42804", "expected a boolean predicate"));
            }
            if bound.aggregate() {
                return Err(Fault::new("42803", "aggregate not allowed here"));
            }
            Ok(bound)
        })
        .transpose()
    }
    fn weak(expr: &Expr) -> bool {
        matches!(expr,Expr::Value(v) if matches!(v.value,Value::Placeholder(_)|Value::Null|Value::SingleQuotedString(_)|Value::EscapedStringLiteral(_)))
    }
    fn pair(&mut self, left: &Expr, right: &Expr, hint: Option<Kind>) -> Result<(Term, Term)> {
        let (a, b) = if Self::weak(left) && !Self::weak(right) {
            let b = self.bind(right, hint)?;
            (self.bind(left, Some(b.kind))?, b)
        } else {
            let a = self.bind(left, hint)?;
            let b = self.bind(
                right,
                if Self::weak(right) {
                    Some(a.kind)
                } else {
                    hint
                },
            )?;
            (a, b)
        };
        let kind = common(a.kind, b.kind)?;
        Ok((a.cast(kind), b.cast(kind)))
    }
    fn value(&mut self, v: &Value, hint: Option<Kind>) -> Result<Term> {
        let (kind, s) = match v {
            Value::Null => return Ok(Term::value(hint.unwrap_or(Text), None)),
            Value::Placeholder(s) => {
                let num: usize = s
                    .strip_prefix('$')
                    .and_then(|n| n.parse().ok())
                    .filter(|n| (1..=4096).contains(n))
                    .ok_or_else(|| Fault::new("42P02", "invalid parameter index"))?;
                if self.params.len() < num {
                    self.params.resize(num, None)
                }
                let kind = *self.params[num - 1].get_or_insert(hint.unwrap_or(Text));
                return Ok(Term::new(kind, Op::Param(num - 1)));
            }
            Value::Number(s, _) => {
                let kind = if s.parse::<i32>().is_ok() {
                    Integer
                } else if s.parse::<i64>().is_ok() {
                    Bigint
                } else {
                    Numeric
                };
                (
                    hint.filter(|k| {
                        numeric(*k) && (!s.contains('.') || matches!(k, Real | Double | Numeric))
                    })
                    .unwrap_or(kind),
                    s.clone(),
                )
            }
            Value::Boolean(v) => (Boolean, v.to_string()),
            Value::HexStringLiteral(s) => (Bytea, format!("\\x{s}")),
            _ => (
                hint.unwrap_or(Text),
                v.clone()
                    .into_string()
                    .ok_or_else(|| Fault::unsupported("literal type"))?,
            ),
        };
        Ok(Term::value(kind, Some(kind.canonical(&s)?)))
    }
    pub fn bind(&mut self, expr: &Expr, hint: Option<Kind>) -> Result<Term> {
        match expr {
            Expr::Identifier(n) => self.column(None, &ident(n)),
            Expr::CompoundIdentifier(names) if names.len() == 2 => {
                self.column(Some(&ident(&names[0])), &ident(&names[1]))
            }
            Expr::Value(v) => self.value(&v.value, hint),
            Expr::TypedString(s) => self.value(&s.value.value, Some(sql_type(&s.data_type)?)),
            Expr::Collate { expr, collation } if name_is_default(collation) => {
                self.bind(expr, hint)
            }
            Expr::Nested(e) => self.bind(e, hint),
            Expr::Cast {
                expr,
                data_type,
                format: None,
                ..
            } => {
                if matches!(
                    data_type.to_string().to_ascii_lowercase().as_str(),
                    "regclass" | "pg_catalog.regclass"
                ) {
                    self.definitions = true;
                    return Ok(Term::new(
                        Integer,
                        Op::Call("regclass".into(), vec![self.bind(expr, Some(Text))?]),
                    ));
                }
                let kind = sql_type(data_type)?;
                Ok(self.bind(expr, Some(kind))?.cast(kind))
            }
            Expr::UnaryOp { op, expr } => {
                let v = self.bind(
                    expr,
                    if *op == Unary::Not {
                        Some(Boolean)
                    } else {
                        hint
                    },
                )?;
                if !(matches!((op, v.kind), (Unary::Not, Boolean))
                    || matches!(op, Unary::Minus | Unary::Plus) && numeric(v.kind))
                {
                    return Err(Fault::unsupported("unary operator or operand type"));
                }
                Ok(Term::new(v.kind, Op::Unary(*op, Box::new(v))))
            }
            Expr::BinaryOp { left, op, right } => {
                let (a, b, kind) = match op {
                    Bin::And | Bin::Or => {
                        let (a, b) = self.pair(left, right, Some(Boolean))?;
                        if a.kind != Boolean {
                            return Err(Fault::new("42804", "boolean operands required"));
                        }
                        (a, b, Boolean)
                    }
                    Bin::Eq | Bin::NotEq | Bin::Gt | Bin::GtEq | Bin::Lt | Bin::LtEq => {
                        let (a, b) = self.pair(left, right, None)?;
                        (a, b, Boolean)
                    }
                    Bin::Plus | Bin::Minus | Bin::Multiply | Bin::Divide | Bin::Modulo => {
                        let (a, b) = self.pair(left, right, hint.filter(|k| numeric(*k)))?;
                        if !numeric(a.kind) {
                            return Err(Fault::new("42804", "numeric operands required"));
                        }
                        let kind = a.kind;
                        (a, b, kind)
                    }
                    Bin::StringConcat => {
                        let a = self.bind(left, Some(Text))?;
                        let b = self.bind(right, Some(Text))?;
                        if a.kind == b.kind && matches!(a.kind, TextArray | SmallintArray) {
                            return Ok(Term::new(a.kind, Op::Call("array_cat".into(), vec![a, b])));
                        }
                        (a, b, Text)
                    }
                    Bin::PGRegexMatch
                    | Bin::PGRegexNotMatch
                    | Bin::PGRegexIMatch
                    | Bin::PGRegexNotIMatch => (
                        self.bind(left, Some(Text))?,
                        self.bind(right, Some(Text))?,
                        Boolean,
                    ),
                    Bin::PGCustomBinaryOperator(parts)
                        if parts.len() == 2 && parts[0] == "pg_catalog" =>
                    {
                        let symbol = parts[1].as_str();
                        if matches!(symbol, "~~" | "!~~" | "~~*" | "!~~*") {
                            return Ok(Term::new(
                                Boolean,
                                Op::Like(
                                    Box::new(self.bind(left, Some(Text))?),
                                    Box::new(self.bind(right, Some(Text))?),
                                    symbol.ends_with('*'),
                                    symbol.starts_with('!'),
                                ),
                            ));
                        }
                        let (op, a, b) = match symbol {
                            "=" | "<>" => {
                                let (a, b) = self.pair(left, right, None)?;
                                (if symbol == "=" { Bin::Eq } else { Bin::NotEq }, a, b)
                            }
                            "~" | "!~" | "~*" | "!~*" => (
                                match symbol {
                                    "~" => Bin::PGRegexMatch,
                                    "!~" => Bin::PGRegexNotMatch,
                                    "~*" => Bin::PGRegexIMatch,
                                    _ => Bin::PGRegexNotIMatch,
                                },
                                self.bind(left, Some(Text))?,
                                self.bind(right, Some(Text))?,
                            ),
                            _ => return Err(Fault::unsupported("catalog operator")),
                        };
                        return Ok(Term::new(Boolean, Op::Binary(op, Box::new(a), Box::new(b))));
                    }
                    Bin::Arrow | Bin::LongArrow => {
                        let json = self.bind(left, Some(Jsonb))?;
                        if json.kind != Jsonb {
                            return Err(Fault::new("42804", "JSONB operand required"));
                        }
                        (
                            json,
                            self.bind(right, Some(Text))?,
                            if matches!(op, Bin::Arrow) {
                                Jsonb
                            } else {
                                Text
                            },
                        )
                    }
                    _ => return Err(Fault::unsupported("binary operator")),
                };
                Ok(Term::new(
                    kind,
                    Op::Binary(op.clone(), Box::new(a), Box::new(b)),
                ))
            }
            Expr::IsNull(e)
            | Expr::IsNotNull(e)
            | Expr::IsFalse(e)
            | Expr::IsNotFalse(e)
            | Expr::IsTrue(e)
            | Expr::IsNotTrue(e)
            | Expr::IsUnknown(e)
            | Expr::IsNotUnknown(e) => {
                let negated = matches!(
                    expr,
                    Expr::IsNotNull(_)
                        | Expr::IsNotFalse(_)
                        | Expr::IsNotTrue(_)
                        | Expr::IsNotUnknown(_)
                );
                let want = match expr {
                    Expr::IsTrue(_) | Expr::IsNotTrue(_) => boolean(true),
                    Expr::IsFalse(_) | Expr::IsNotFalse(_) => boolean(false),
                    _ => None,
                };
                let v = self.bind(e, want.as_ref().map(|_| Boolean))?;
                if want.is_some() && v.kind != Boolean {
                    return Err(Fault::new("42804", "expected a boolean operand"));
                }
                Ok(Term::new(Boolean, Op::Is(Box::new(v), want, negated)))
            }
            Expr::IsDistinctFrom(a, b) | Expr::IsNotDistinctFrom(a, b) => {
                let (a, b) = self.pair(a, b, None)?;
                Ok(Term::new(
                    Boolean,
                    Op::Distinct(
                        Box::new(a),
                        Box::new(b),
                        matches!(expr, Expr::IsNotDistinctFrom(..)),
                    ),
                ))
            }
            Expr::InList {
                expr,
                list,
                negated,
            } => {
                let v = self.bind(expr, None)?;
                let items = list
                    .iter()
                    .map(|x| self.bind(x, Some(v.kind)).map(|arg| arg.cast(v.kind)))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Term::new(Boolean, Op::In(Arc::new(v), items, *negated)))
            }
            Expr::Between {
                expr,
                low,
                high,
                negated,
            } => {
                let v = self.bind(expr, None)?;
                let l = self.bind(low, Some(v.kind))?.cast(v.kind);
                let h = self.bind(high, Some(v.kind))?.cast(v.kind);
                let a = Term::new(
                    Boolean,
                    Op::Binary(Bin::GtEq, Box::new(v.clone()), Box::new(l)),
                );
                let b = Term::new(Boolean, Op::Binary(Bin::LtEq, Box::new(v), Box::new(h)));
                let between = Term::new(Boolean, Op::Binary(Bin::And, Box::new(a), Box::new(b)));
                Ok(if *negated {
                    Term::new(Boolean, Op::Unary(Unary::Not, Box::new(between)))
                } else {
                    between
                })
            }
            Expr::Like {
                expr: e,
                negated,
                pattern,
                escape_char: None,
                any: false,
            }
            | Expr::ILike {
                expr: e,
                negated,
                pattern,
                escape_char: None,
                any: false,
            } => Ok(Term::new(
                Boolean,
                Op::Like(
                    Box::new(self.bind(e, Some(Text))?),
                    Box::new(self.bind(pattern, Some(Text))?),
                    matches!(expr, Expr::ILike { .. }),
                    *negated,
                ),
            )),
            Expr::Case {
                operand,
                conditions,
                else_result,
                ..
            } => {
                let mut kind = hint;
                let mut branches = Vec::new();
                for branch in conditions {
                    let cond = if let Some(left) = operand {
                        let (l, r) = self.pair(left, &branch.condition, None)?;
                        Term::new(Boolean, Op::Binary(Bin::Eq, Box::new(l), Box::new(r)))
                    } else {
                        self.bind(&branch.condition, Some(Boolean))?
                    };
                    if cond.kind != Boolean {
                        return Err(Fault::new("42804", "expected a boolean case condition"));
                    }
                    let value = self.bind(&branch.result, kind)?;
                    let target = *kind.get_or_insert(value.kind);
                    branches.push((cond, value.cast(target)));
                }
                let kind = kind.unwrap_or(Text);
                let otherwise = if let Some(e) = else_result {
                    self.bind(e, Some(kind))?.cast(kind)
                } else {
                    Term::value(kind, None)
                };
                Ok(Term::new(kind, Op::Case(branches, Box::new(otherwise))))
            }
            Expr::CompoundFieldAccess { root, access_chain } => {
                if let [ast::AccessExpr::Dot(Expr::Identifier(field))] = access_chain.as_slice() {
                    let term = self.bind(root, None)?;
                    if term.kind != Jsonb {
                        return Err(Fault::new("42804", "expected expanded array record"));
                    }
                    let (kind, access) = match ident(field).as_str() {
                        "n" => (Integer, "array_record_number"),
                        "x" => (Smallint, "array_record_value"),
                        _ => return Err(Fault::new("42703", "unknown array record field")),
                    };
                    return Ok(Term::new(kind, Op::Call(access.into(), vec![term])));
                }
                use ast::{
                    AccessExpr::{Dot, Subscript},
                    Subscript::Index,
                };
                let (v, index) = match (root.as_ref(), access_chain.as_slice()) {
                    (root, [Subscript(Index { index })]) => {
                        (self.bind(root, Some(TextArray))?, index)
                    }
                    (
                        Expr::Identifier(alias),
                        [Dot(Expr::Identifier(field)), Subscript(Index { index })],
                    ) => (self.column(Some(&ident(alias)), &ident(field))?, index),
                    _ => return Err(Fault::unsupported("multidimensional array")),
                };
                let element = match v.kind {
                    TextArray => Text,
                    SmallintArray => Smallint,
                    _ => return Err(Fault::new("42804", "expected array")),
                };
                Ok(Term::new(
                    element,
                    Op::Call(
                        "array_item".into(),
                        vec![v, self.bind(index, Some(Integer))?],
                    ),
                ))
            }
            Expr::AnyOp {
                left,
                compare_op: Bin::Eq,
                right,
                ..
            } => {
                let left = self.bind(left, None)?;
                let right = self.bind(right, Some(TextArray))?;
                if !matches!(right.kind, TextArray | SmallintArray) {
                    return Err(Fault::new("42804", "expected array"));
                }
                Ok(Term::new(
                    Boolean,
                    Op::Call("any_eq".into(), vec![left, right]),
                ))
            }
            Expr::Array(arr) => {
                let args = arr
                    .elem
                    .iter()
                    .map(|e| self.bind(e, Some(Text)))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Term::new(TextArray, Op::Call("array".into(), args)))
            }
            Expr::Subquery(q) => self.nested(q, None, None),
            Expr::Exists { subquery, negated } => self.nested(subquery, Some(*negated), None),
            Expr::InSubquery {
                expr,
                subquery,
                negated,
            } => {
                let left = self.bind(expr, None)?;
                self.nested(subquery, Some(*negated), Some(left))
            }
            Expr::Function(f) => self.function(f, hint),
            _ => Err(Fault::unsupported(
                "expression is not supported in this preview",
            )),
        }
    }
    fn function(&mut self, f: &ast::Function, hint: Option<Kind>) -> Result<Term> {
        let name = super::name(&f.name)?;
        if matches!(
            name.as_str(),
            "pg_table_is_visible" | "pg_get_indexdef" | "pg_get_constraintdef"
        ) {
            self.definitions = true;
        }
        if f.filter.is_some()
            || f.over.is_some()
            || !f.within_group.is_empty()
            || f.null_treatment.is_some()
        {
            return Err(Fault::unsupported("function modifiers"));
        }
        let mut values = Vec::new();
        let mut wildcard = false;
        let mut distinct = false;
        match &f.args {
            FunctionArguments::Subquery(q) if name == "array" => return self.array_query(q),
            FunctionArguments::None => {}
            FunctionArguments::List(args) if args.clauses.is_empty() => {
                distinct = matches!(
                    args.duplicate_treatment,
                    Some(ast::DuplicateTreatment::Distinct)
                );
                for arg in &args.args {
                    match arg {
                        FunctionArg::Unnamed(FunctionArgExpr::Expr(e)) => values.push(e),
                        FunctionArg::Unnamed(FunctionArgExpr::Wildcard) => wildcard = true,
                        _ => return Err(Fault::unsupported("function argument")),
                    }
                }
            }
            _ => return Err(Fault::unsupported("function arguments")),
        }
        if matches!(name.as_str(), "count" | "min" | "max" | "sum" | "avg") {
            let arg = if values.len() == 1 && !wildcard {
                Some(Box::new(self.bind(values[0], None)?))
            } else if values.is_empty() && wildcard && name == "count" && !distinct {
                None
            } else {
                return Err(Fault::invalid("invalid aggregate argument"));
            };
            if arg.as_ref().is_some_and(|x| x.aggregate()) {
                return Err(Fault::new("42803", "nested aggregate"));
            }
            let source = arg.as_ref().map_or(Bigint, |t| t.kind);
            let kind = match name.as_str() {
                "count" => Bigint,
                "avg" | "sum" if !numeric(source) => {
                    return Err(Fault::new("42804", "expected numeric input"));
                }
                "avg" | "sum" if matches!(source, Double | Real) => Double,
                "sum" if matches!(source, Smallint | Integer) => Bigint,
                "avg" | "sum" => Numeric,
                _ => source,
            };
            return Ok(Term::new(kind, Op::Aggregate(name, arg, distinct)));
        }
        if wildcard || distinct {
            return Err(Fault::invalid("invalid function arguments"));
        }
        let mut args = vec![];
        let kind = match (name.as_str(), values.len()) {
            (
                "version" | "current_database" | "current_catalog" | "current_schema"
                | "current_user" | "session_user" | "user",
                0,
            ) => Text,
            ("current_setting", 1 | 2) => {
                let table = super::catalog::schema("pg_settings").ok_or_else(Fault::internal)?;
                self.known.insert(table.name.clone(), Arc::new(table));
                args.push(self.bind(values[0], Some(Text))?);
                if let Some(arg) = values.get(1) {
                    args.push(self.bind(arg, Some(Boolean))?);
                }
                Text
            }
            ("pg_size_pretty", 1) => {
                args.push(self.bind(values[0], Some(Bigint))?);
                Text
            }
            (
                "pg_database_size"
                | "pg_relation_size"
                | "pg_table_size"
                | "pg_total_relation_size"
                | "pg_indexes_size",
                1,
            ) => {
                self.sizes = true;
                args.push(self.bind(values[0], Some(Text))?);
                Bigint
            }
            ("has_database_privilege" | "pg_has_role", 2) => {
                for v in values {
                    args.push(self.bind(v, Some(Text))?);
                }
                Boolean
            }
            ("pg_table_is_visible" | "pg_get_userbyid" | "pg_type_is_visible", 1) => {
                args.push(self.bind(values[0], Some(Integer))?);
                if name == "pg_get_userbyid" {
                    Text
                } else {
                    Boolean
                }
            }
            ("shobj_description", 2) | ("obj_description", 1 | 2) | ("col_description", 2) => {
                args.push(self.bind(values[0], Some(Integer))?);
                if let Some(object) = values.get(1) {
                    let kind = if name == "col_description" {
                        Integer
                    } else {
                        Text
                    };
                    args.push(self.bind(object, Some(kind))?);
                }
                Text
            }
            ("pg_get_indexdef", 1 | 3)
            | ("pg_get_constraintdef", 1 | 2)
            | ("format_type", 2)
            | ("pg_get_expr", 2..=3) => {
                for arg in values {
                    args.push(self.bind(arg, None)?);
                }
                Text
            }
            ("pg_encoding_to_char" | "pg_get_statisticsobjdef_columns", 1) => {
                args.push(self.bind(values[0], Some(Integer))?);
                Text
            }
            ("array_to_string", 2) => {
                for v in values {
                    args.push(self.bind(v, Some(Text))?);
                }
                Text
            }
            ("string_agg", 2) => {
                let term = self.bind(values[0], Some(Text))?;
                let sep = self.bind(values[1], Some(Text))?;
                if term.aggregate() || sep.aggregate() {
                    return Err(Fault::new("42803", "nested aggregate"));
                }
                return Ok(Term::new(Text, Op::JoinText(Box::new(term), Box::new(sep))));
            }
            ("pg_relation_is_publishable", 1) => {
                args.push(self.bind(values[0], Some(Integer))?);
                Boolean
            }
            ("array_upper" | "array_length", 2) | ("cardinality", 1) => {
                let array = self.bind(values[0], Some(TextArray))?;
                if !matches!(array.kind, TextArray | SmallintArray) {
                    return Err(Fault::new("42804", "expected array argument"));
                }
                args.push(array);
                if let Some(dimension) = values.get(1) {
                    args.push(self.bind(dimension, Some(Integer))?.cast(Integer));
                }
                Integer
            }
            ("pg_backend_pid", 0) => Integer,
            ("pg_is_in_recovery", 0) => Boolean,
            ("now" | "current_timestamp" | "transaction_timestamp", 0) => Timestamptz,
            ("current_date", 0) => Date,
            ("pg_sleep", 1) => {
                args.push(self.bind(values[0], Some(Double))?.cast(Double));
                Text
            }
            ("lower" | "upper" | "length" | "char_length" | "octet_length", 1) => {
                args.push(self.bind(values[0], Some(Text))?);
                if matches!(name.as_str(), "lower" | "upper") {
                    Text
                } else {
                    Integer
                }
            }
            ("abs", 1) => {
                let v = self.bind(values[0], hint)?;
                if !numeric(v.kind) {
                    return Err(Fault::new("42804", "expected numeric input"));
                }
                let kind = v.kind;
                args.push(v);
                kind
            }
            ("concat", 1..) | ("concat_ws", 2..) => {
                for v in values {
                    args.push(self.bind(v, None)?);
                }
                Text
            }
            ("coalesce", 1..) | ("nullif", 2) => {
                let first = values
                    .iter()
                    .find(|e| !Self::weak(e))
                    .copied()
                    .unwrap_or(values[0]);
                let kind = self.bind(first, hint)?.kind;
                for v in values {
                    args.push(self.bind(v, Some(kind))?.cast(kind));
                }
                kind
            }
            _ => {
                return Err(Fault::unsupported(format!(
                    "unsupported function signature {name}"
                )));
            }
        };
        Ok(Term::new(kind, Op::Call(name, args)))
    }
}

fn name_is_default(name: &ast::ObjectName) -> bool {
    matches!(
        name.to_string().as_str(),
        "pg_catalog.default" | "default" | "C" | "\"C\""
    )
}
