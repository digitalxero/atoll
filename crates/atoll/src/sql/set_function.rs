//! One-column set-returning functions. Both SELECT and nested FROM use
//! the same row and byte budgets, including correlated outer columns.
use super::{
    Eval, Term,
    expr::{Binder, Op},
    name,
};
use crate::{
    error::{Fault, Result},
    schema::{Cell, Kind, MAX_RESULT, MAX_ROWS, Row, smallint_array, text_array},
};
use sqlparser::ast::{Expr, FunctionArg, FunctionArgExpr, FunctionArguments};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SetFunction {
    Series(Term, Term),
    Unnest(Term),
    PartitionAncestors(Term),
}
impl SetFunction {
    pub fn recognizes(name: &str) -> bool {
        matches!(
            name,
            "generate_series" | "unnest" | "pg_partition_ancestors"
        )
    }

    pub fn projection(b: &mut Binder, expr: &Expr) -> Result<Option<(String, Self)>> {
        let Expr::Function(f) = expr else {
            return Ok(None);
        };
        let function = name(&f.name)?;
        if !Self::recognizes(&function) {
            return Ok(None);
        }
        let FunctionArguments::List(list) = &f.args else {
            return Err(Fault::unsupported("set function arguments"));
        };
        if list.duplicate_treatment.is_some()
            || !list.clauses.is_empty()
            || !matches!(f.parameters, FunctionArguments::None)
            || f.over.is_some()
            || f.filter.is_some()
            || f.null_treatment.is_some()
            || !f.within_group.is_empty()
        {
            return Err(Fault::unsupported("set function modifier"));
        }
        let set = Self::bind(b, &function, &list.args)?;
        Ok(Some((function, set)))
    }

    pub fn bind(b: &mut Binder, function: &str, args: &[FunctionArg]) -> Result<Self> {
        use FunctionArg::Unnamed;
        use FunctionArgExpr::Expr as Value;
        use Kind::*;
        let mut argument = |expr: &Expr, kind| {
            let term = b.bind(expr, Some(kind))?;
            if term.aggregate() {
                return Err(Fault::unsupported("aggregate set function argument"));
            }
            Ok(term)
        };
        match (function, args) {
            ("generate_series", [Unnamed(Value(start)), Unnamed(Value(end))]) => Ok(Self::Series(
                argument(start, Integer)?,
                argument(end, Integer)?,
            )),
            ("unnest", [Unnamed(Value(input))]) => {
                let term = argument(input, TextArray)?;
                if !matches!(term.kind, TextArray | SmallintArray) {
                    return Err(Fault::new("42804", "expected array argument"));
                }
                Ok(Self::Unnest(term))
            }
            ("pg_partition_ancestors", [Unnamed(Value(input))]) => {
                let term = argument(input, Text)?;
                b.definitions = true;
                Ok(Self::PartitionAncestors(Term {
                    kind: Integer,
                    op: Op::Call("regclass".into(), vec![term]),
                }))
            }
            _ => Err(Fault::unsupported("set function signature")),
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Self::Series(..) | Self::PartitionAncestors(_) => Kind::Integer,
            Self::Unnest(t) if t.kind == Kind::SmallintArray => Kind::Smallint,
            Self::Unnest(_) => Kind::Text,
        }
    }

    fn values(&self, ctx: &Eval<'_>, row: &[Cell]) -> Result<Vec<Cell>> {
        match self {
            Self::PartitionAncestors(id) => {
                // Resolve regclass even for empty sets. Atoll shards are
                // internal to one relation and have no pg_inherits rows.
                id.eval(ctx, row, None)?;
                Ok(Vec::new())
            }
            Self::Unnest(input) => {
                let Some(raw) = input.eval(ctx, row, None)? else {
                    return Ok(Vec::new());
                };
                if input.kind == Kind::SmallintArray {
                    return Ok(smallint_array(&raw)?
                        .into_iter()
                        .map(|v| v.map(|n| n.to_string()))
                        .collect());
                }
                text_array(&raw)
            }
            Self::Series(a, b) => {
                let bound = |term: &Term| {
                    term.eval(ctx, row, None)?
                        .map(|v| {
                            v.parse::<i32>()
                                .map_err(|_| Fault::invalid("expected integer bounds"))
                        })
                        .transpose()
                };
                let (Some(start), Some(end)) = (bound(a)?, bound(b)?) else {
                    return Ok(Vec::new());
                };
                if i64::from(end) - i64::from(start) >= MAX_ROWS as i64 {
                    return Err(Fault::too_large());
                }
                Ok((start..=end).map(|n| Some(n.to_string())).collect())
            }
        }
    }

    pub fn expand(&self, ctx: &Eval<'_>, rows: Vec<Arc<Row>>) -> Result<Vec<Arc<Row>>> {
        let mut output = Vec::new();
        let mut bytes = 0;
        let size = |v: &Cell| v.as_ref().map_or(4, |s| s.len() + 4);
        for row in rows {
            let width = row.iter().map(size).sum::<usize>();
            for item in self.values(ctx, &row)? {
                bytes += width + size(&item);
                if bytes > MAX_RESULT || output.len() >= MAX_ROWS {
                    return Err(Fault::too_large());
                }
                let mut copy = row.as_ref().clone();
                copy.push(item);
                output.push(Arc::new(copy));
            }
        }
        Ok(output)
    }
}
