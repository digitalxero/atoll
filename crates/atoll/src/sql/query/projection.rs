//! Operations that run after WHERE and before projection, DISTINCT and LIMIT.
//! Hidden result columns live at the end of a query row. They are never
//! registered with the wildcard or name resolver.
use super::*;
use crate::sql::set_function::SetFunction;
use ast::{FunctionArg, FunctionArgExpr, FunctionArguments, SelectItem};

struct Ranking {
    function: String,
    partitions: Vec<Term>,
    orders: Vec<Order>,
}
#[derive(Default)]
pub(super) struct Computed {
    rankings: Vec<Ranking>,
    expansion: Option<Term>,
    set: Option<SetFunction>,
}

fn expression(item: &SelectItem) -> Option<&Expr> {
    match item {
        SelectItem::ExprWithAlias { expr, .. } | SelectItem::UnnamedExpr(expr) => Some(expr),
        _ => None,
    }
}

fn expansion(input: &Expr) -> Option<(&Expr, Option<String>)> {
    let (mut root, part) = match input {
        Expr::CompoundFieldAccess { root, access_chain } => {
            let [ast::AccessExpr::Dot(Expr::Identifier(field))] = access_chain.as_slice() else {
                return None;
            };
            (root.as_ref(), Some(ident(field)))
        }
        e => (e, None),
    };
    while let Expr::Nested(n) = root {
        root = n;
    }
    let Expr::Function(f) = root else { return None };
    if name(&f.name).ok()?.as_str() != "information_schema._pg_expandarray"
        || f.over.is_some()
        || f.filter.is_some()
        || !f.within_group.is_empty()
        || f.null_treatment.is_some()
    {
        return None;
    }
    let FunctionArguments::List(list) = &f.args else {
        return None;
    };
    let [FunctionArg::Unnamed(FunctionArgExpr::Expr(arg))] = list.args.as_slice() else {
        return None;
    };
    if list.duplicate_treatment.is_some() || !list.clauses.is_empty() {
        return None;
    }
    Some((arg, part))
}

fn field(item: &SelectItem, default: String, index: usize, kind: Kind) -> (Field, Term) {
    let name = match item {
        SelectItem::ExprWithAlias { alias, .. } => ident(alias),
        _ => default,
    };
    (
        Field { name, kind },
        Term {
            kind,
            op: Op::Column(index),
        },
    )
}
fn cost(row: &[Cell]) -> usize {
    row.iter()
        .map(|value| value.as_ref().map_or(4, |v| v.len() + 4))
        .sum()
}

impl Computed {
    pub(super) fn active(&self) -> bool {
        self.expansion.is_some() || self.set.is_some() || !self.rankings.is_empty()
    }

    pub(super) fn bind(&mut self, b: &mut Binder, items: &[SelectItem]) -> Result<Output> {
        let mut out = Vec::new();
        let start = b.columns.len();
        let ranks = items
            .iter()
            .filter(|item| matches!(expression(item),Some(Expr::Function(f)) if f.over.is_some()))
            .count();
        if ranks > 32 {
            return Err(Fault::too_large());
        }
        for item in items {
            if let Some(Expr::Function(f)) = expression(item)
                && let Some(ast::WindowType::WindowSpec(spec)) = &f.over
            {
                let function = name(&f.name)?;
                if !matches!(function.as_str(), "row_number" | "rank" | "dense_rank")
                    || !matches!(&f.args,FunctionArguments::List(list) if list.args.is_empty() && list.duplicate_treatment.is_none() && list.clauses.is_empty())
                    || f.filter.is_some()
                    || !f.within_group.is_empty()
                    || f.null_treatment.is_some()
                    || spec.window_frame.is_some()
                    || spec.window_name.is_some()
                {
                    return Err(Fault::unsupported("window function or modifier"));
                }
                let partitions = spec
                    .partition_by
                    .iter()
                    .map(|expr| b.bind(expr, None))
                    .collect::<Result<Vec<_>>>()?;
                let orders = spec
                    .order_by
                    .iter()
                    .map(|item| {
                        if item.with_fill.is_some() {
                            return Err(Fault::unsupported("window order modifier"));
                        }
                        let ascending = item.options.asc.unwrap_or(true);
                        Ok(Order {
                            value: b.bind(&item.expr, None)?,
                            ascending,
                            nulls_first: item.options.nulls_first.unwrap_or(!ascending),
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                if partitions
                    .iter()
                    .chain(orders.iter().map(|o| &o.value))
                    .any(Term::aggregate)
                {
                    return Err(Fault::unsupported("aggregate in window specification"));
                }
                out.push(field(
                    item,
                    function.clone(),
                    start + self.rankings.len(),
                    Kind::Bigint,
                ));
                self.rankings.push(Ranking {
                    function,
                    partitions,
                    orders,
                });
            } else if let Some((input, part)) = expression(item).and_then(expansion) {
                let bound = b.bind(input, Some(Kind::SmallintArray))?;
                if bound.kind != Kind::SmallintArray
                    || bound.aggregate()
                    || self.set.is_some()
                    || self.expansion.as_ref().is_some_and(|old| old != &bound)
                {
                    return Err(Fault::unsupported(
                        "one smallint array expansion per SELECT",
                    ));
                }
                self.expansion = Some(bound);
                let (n, kind) = match part.as_deref() {
                    None => (0, Kind::Jsonb),
                    Some("x") => (1, Kind::Smallint),
                    Some("n") => (2, Kind::Integer),
                    Some(_) => return Err(Fault::new("42703", "unknown array record field")),
                };
                out.push(field(
                    item,
                    part.unwrap_or_else(|| "_pg_expandarray".into()),
                    start + ranks + n,
                    kind,
                ));
            } else if let Some(expr) = expression(item)
                && let Some((function, set)) = SetFunction::projection(b, expr)?
            {
                if self.expansion.is_some() || self.set.is_some() {
                    return Err(Fault::unsupported("one set function per SELECT"));
                }
                out.push(field(item, function, start + ranks, set.kind()));
                self.set = Some(set);
            } else {
                out.extend(b.project(std::slice::from_ref(item))?);
            }
            if out.len() > 1024 {
                return Err(Fault::too_large());
            }
        }
        Ok(out)
    }

    pub(super) fn evaluate(&self, ctx: &Eval<'_>, rows: &mut Vec<Arc<Row>>) -> Result<()> {
        let mut bytes = 0;
        for spec in &self.rankings {
            let mut partitions = HashMap::<Row, Vec<(usize, Row)>>::new();
            let mut used = 0;
            for (index, row) in rows.iter().enumerate() {
                let key = spec
                    .partitions
                    .iter()
                    .map(|e| e.eval(ctx, row, None))
                    .collect::<Result<Row>>()?;
                let order = spec
                    .orders
                    .iter()
                    .map(|o| o.value.eval(ctx, row, None))
                    .collect::<Result<Row>>()?;
                used += cost(&key) + cost(&order);
                if used > MAX_RESULT {
                    return Err(Fault::too_large());
                }
                partitions.entry(key).or_default().push((index, order));
            }
            for mut members in partitions.into_values() {
                members.sort_by(|a, b| compare(&spec.orders, &a.1, &b.1));
                let (mut rank, mut dense) = (0, 0);
                for (i, (idx, key)) in members.iter().enumerate() {
                    if i == 0 || !compare(&spec.orders, key, &members[i - 1].1).is_eq() {
                        rank = i + 1;
                        dense += 1;
                    }
                    let result = match spec.function.as_str() {
                        "rank" => rank,
                        "dense_rank" => dense,
                        _ => i + 1,
                    }
                    .to_string();
                    bytes += result.len() + 4;
                    if bytes > MAX_RESULT {
                        return Err(Fault::too_large());
                    }
                    Arc::make_mut(&mut rows[*idx]).push(Some(result));
                }
            }
        }
        if let Some(set) = &self.set {
            *rows = set.expand(ctx, std::mem::take(rows))?;
        }
        if let Some(values) = &self.expansion {
            let mut expanded = Vec::new();
            let mut total = 0;
            for row in rows.drain(..) {
                let Some(raw) = values.eval(ctx, &row, None)? else {
                    continue;
                };
                let size = cost(&row);
                for (i, x) in crate::schema::smallint_array(&raw)?.into_iter().enumerate() {
                    let n = i + 1;
                    total += size + 64;
                    if total > MAX_RESULT || expanded.len() >= MAX_ROWS * 16 {
                        return Err(Fault::too_large());
                    }
                    let mut copy = row.as_ref().clone();
                    copy.push(Some(serde_json::json!({"x":x,"n":n}).to_string()));
                    copy.push(x.map(|n| n.to_string()));
                    copy.push(Some(n.to_string()));
                    expanded.push(Arc::new(copy));
                }
            }
            *rows = expanded;
        }
        Ok(())
    }
}
