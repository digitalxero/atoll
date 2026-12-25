//! Correlated scalar, IN and EXISTS subqueries. All input relations are loaded
//! through the same placement-aware view and checked against outer revisions.
use super::{
    Eval, Session, Term,
    expr::{Binder, Op},
    name,
    query::{Join, source_name},
    set_function::SetFunction,
};
use crate::{
    error::{Fault, Result},
    schema::{Cell, Kind},
};
use sqlparser::ast::{
    BinaryOperator, Expr, GroupByExpr, Query, SelectItem, SetExpr, SetOperator, SetQuantifier,
    visit_expressions, visit_relations,
};
use std::{collections::BTreeSet, ops::ControlFlow, sync::Arc};

pub(super) async fn preload(s: &Session, q: &Query, b: &mut Binder) -> Result<()> {
    let mut names = BTreeSet::new();
    let visited = visit_expressions(q, |e| match e {
        Expr::Function(sqlparser::ast::Function {
            args: sqlparser::ast::FunctionArguments::Subquery(sub),
            ..
        })
        | Expr::Subquery(sub)
        | Expr::Exists { subquery: sub, .. }
        | Expr::InSubquery { subquery: sub, .. } => {
            visit_relations(sub.as_ref(), |n| match name(n) {
                Ok(n) => {
                    if !SetFunction::recognizes(&n) {
                        names.insert(n);
                    }
                    ControlFlow::Continue(())
                }
                Err(e) => ControlFlow::Break(e),
            })
        }
        _ => ControlFlow::Continue(()),
    });
    if let ControlFlow::Break(e) = visited {
        return Err(e);
    }
    if names.len() > 16 {
        return Err(Fault::too_large());
    }
    for n in names {
        b.known.insert(n.clone(), s.schema(&n).await?);
    }
    Ok(())
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Nested {
    relations: Vec<Source>,
    predicate: Option<Term>,
    projection: Term,
    negate: Option<bool>,
    left: Option<Arc<Term>>,
    expansion: Option<SetFunction>,
    array: bool,
    sorted: bool,
}
#[derive(Clone, Debug, PartialEq)]
enum Source {
    Table(String, Join),
    Function(SetFunction),
}
impl Binder {
    pub fn array_query(&mut self, q: &Query) -> Result<Term> {
        let mut query = q.clone();
        let sorted = if let Some(order) = query.order_by.take() {
            if order.to_string() != "ORDER BY 1" {
                return Err(Fault::unsupported("array ordering"));
            }
            true
        } else {
            false
        };
        let mut term = self.nested(&query, None, None)?;
        if let Op::Subquery(nested) = &mut term.op {
            if nested.projection.aggregate() {
                return Err(Fault::unsupported("aggregate array subquery"));
            }
            nested.array = true;
            nested.sorted = sorted;
        }
        term.kind = Kind::TextArray;
        Ok(term)
    }

    pub fn nested(&mut self, q: &Query, negate: Option<bool>, left: Option<Term>) -> Result<Term> {
        if q.with.is_some()
            || q.limit_clause.is_some()
            || q.order_by.is_some()
            || q.fetch.is_some()
            || !q.locks.is_empty()
        {
            return Err(Fault::unsupported("subquery shape"));
        }
        self.nested_set(&q.body, negate, left.map(Arc::new))
    }

    fn nested_set(
        &mut self,
        body: &SetExpr,
        negate: Option<bool>,
        left: Option<Arc<Term>>,
    ) -> Result<Term> {
        let invalid = || Fault::unsupported("subquery shape");
        // Duplicates cannot change IN or EXISTS. Combine each arm's truth
        // value with SQL's three-valued logic and share the bound left side.
        if let Some(negative) = negate {
            if let SetExpr::SetOperation {
                op: SetOperator::Union,
                set_quantifier: SetQuantifier::All | SetQuantifier::Distinct | SetQuantifier::None,
                left: a,
                right: b,
            } = body
            {
                let a = self.nested_set(a, negate, left.clone())?;
                let b = self.nested_set(b, negate, left)?;
                let op = if negative {
                    BinaryOperator::And
                } else {
                    BinaryOperator::Or
                };
                return Ok(Term {
                    kind: Kind::Boolean,
                    op: Op::Binary(op, Box::new(a), Box::new(b)),
                });
            }
            if let SetExpr::Values(v) = body {
                if v.rows.is_empty() || v.rows.len() > crate::schema::MAX_ROWS {
                    return Err(invalid());
                }
                let mut terms = Vec::with_capacity(v.rows.len());
                for row in &v.rows {
                    let [value] = row.as_slice() else {
                        return Err(invalid());
                    };
                    let t = self.bind(value, left.as_ref().map(|a| a.kind))?;
                    if t.aggregate() {
                        return Err(Fault::new("42803", "aggregate in VALUES"));
                    }
                    if let Some(a) = &left {
                        terms.push(t.cast(a.kind));
                    }
                }
                let op = match left {
                    Some(a) => Op::In(a, terms, negative),
                    None => Op::Constant(Some((!negative).to_string())),
                };
                return Ok(Term {
                    kind: Kind::Boolean,
                    op,
                });
            }
        }
        let SetExpr::Select(s) = body else {
            return Err(invalid());
        };
        if s.distinct.is_some()
            || s.into.is_some()
            || s.having.is_some()
            || !matches!(&s.group_by,GroupByExpr::Expressions(exprs,mods) if exprs.is_empty()&&mods.is_empty())
            || s.from.iter().map(|src| 1 + src.joins.len()).sum::<usize>() > 4
        {
            return Err(invalid());
        }
        let outer = self.outer;
        self.outer = self.columns.len();
        let mut relations = Vec::new();
        let mut aliases = BTreeSet::new();
        for source in &s.from {
            use sqlparser::ast::TableFactor;
            if let TableFactor::Table {
                name: n,
                args: Some(args),
                alias,
                with_ordinality: false,
                ..
            } = &source.relation
            {
                let function = name(n)?;
                let alias = alias
                    .as_ref()
                    .map(|a| super::ident(&a.name))
                    .unwrap_or_else(|| function.clone());
                if !source.joins.is_empty() || !aliases.insert(alias.clone()) {
                    return Err(invalid());
                }
                let set = SetFunction::bind(self, &function, &args.args)?;
                let kind = set.kind();
                relations.push(Source::Function(set));
                self.columns
                    .push((alias.clone(), super::Field { name: alias, kind }));
                continue;
            }
            let first = std::iter::once((&source.relation, None));
            let joined = source
                .joins
                .iter()
                .map(|j| (&j.relation, Some(&j.join_operator)));
            for (factor, op) in first.chain(joined) {
                let (n, alias) = source_name(factor)?;
                if !aliases.insert(alias.clone()) {
                    return Err(Fault::new("42712", "duplicate source alias"));
                }
                let table = self.known.get(&n).cloned().ok_or_else(invalid)?;
                self.add(&table, &alias);
                let join = match op {
                    Some(op) => Join::bind(self, op, table.columns.len())?,
                    None => Join::default(),
                };
                relations.push(Source::Table(n, join));
            }
        }
        let predicate = self.predicate(s.selection.as_ref())?;
        let expr = match s.projection.as_slice() {
            [SelectItem::UnnamedExpr(expr)] | [SelectItem::ExprWithAlias { expr, .. }] => {
                Some(expr)
            }
            _ => None,
        };
        let expansion = if let Some(expr) = expr {
            SetFunction::projection(self, expr)?.map(|(_, set)| set)
        } else {
            None
        };
        let projection = if let Some(set) = &expansion {
            Term {
                kind: set.kind(),
                op: Op::Column(self.columns.len()),
            }
        } else if negate.is_some() && left.is_none() {
            Term {
                op: Op::Constant(Some("true".into())),
                kind: Kind::Boolean,
            }
        } else {
            self.bind(expr.ok_or_else(invalid)?, left.as_ref().map(|l| l.kind))?
        };
        self.columns.truncate(self.outer);
        self.outer = outer;
        let kind = if negate.is_some() {
            Kind::Boolean
        } else {
            projection.kind
        };
        Ok(Term {
            kind,
            op: Op::Subquery(Box::new(Nested {
                relations,
                predicate,
                projection,
                expansion,
                negate,
                left,
                array: false,
                sorted: false,
            })),
        })
    }
}
impl Nested {
    pub fn evaluate(&self, ctx: &Eval<'_>, outer: &[Cell]) -> Result<Cell> {
        let mut candidates = vec![Arc::new(outer.to_vec())];
        for relation in &self.relations {
            candidates = match relation {
                Source::Table(name, join) => {
                    let rows = ctx.relations.get(name).ok_or_else(Fault::internal)?;
                    join.apply(ctx, candidates, rows, crate::schema::MAX_ROWS)?
                }
                Source::Function(set) => set.expand(ctx, candidates)?,
            };
        }
        let mut matched = Vec::new();
        for row in candidates {
            if let Some(condition) = &self.predicate
                && !condition.test(ctx, &row)?
            {
                continue;
            }
            matched.push(row);
        }
        if let Some(set) = &self.expansion {
            matched = set.expand(ctx, matched)?;
        }
        if self.array {
            let mut values = matched
                .iter()
                .map(|r| self.projection.eval(ctx, r, None))
                .collect::<Result<Vec<_>>>()?;
            if self.sorted {
                values.sort_by(|a, b| match (a, b) {
                    (Some(l), Some(r)) => self.projection.kind.compare(l, r),
                    _ => a.is_none().cmp(&b.is_none()),
                });
            }
            return Ok(Some(
                serde_json::to_string(&values).map_err(|_| Fault::internal())?,
            ));
        }
        if self.projection.aggregate() {
            if !self.projection.grouped(&[]) {
                return Err(Fault::new("42803", "ungrouped aggregate column"));
            }
            let value = self.projection.eval(ctx, outer, Some(&matched))?;
            if self.left.is_none() {
                return Ok(value);
            }
            return self.contains(ctx, outer, vec![value]);
        }
        if let Some(negate) = self.negate {
            if self.left.is_none() {
                return Ok(Some((matched.is_empty() == negate).to_string()));
            }
            let values = matched
                .iter()
                .map(|row| self.projection.eval(ctx, row, None))
                .collect::<Result<Vec<_>>>()?;
            return self.contains(ctx, outer, values);
        }
        match matched.as_slice() {
            [] => Ok(None),
            [row] => self.projection.eval(ctx, row, None),
            _ => Err(Fault::new(
                "21000",
                "scalar subquery returned more than one row",
            )),
        }
    }
    fn contains(&self, ctx: &Eval<'_>, outer: &[Cell], values: Vec<Cell>) -> Result<Cell> {
        let left = self
            .left
            .as_ref()
            .ok_or_else(Fault::internal)?
            .eval(ctx, outer, None)?;
        let negate = self.negate.unwrap_or(false);
        if left.is_some() && values.contains(&left) {
            return Ok(Some((!negate).to_string()));
        }
        if !values.is_empty() && (left.is_none() || values.iter().any(Option::is_none)) {
            return Ok(None);
        }
        Ok(Some(negate.to_string()))
    }
}
