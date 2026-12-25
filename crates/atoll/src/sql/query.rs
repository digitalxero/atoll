mod projection;
use super::expr::{Binder, Op};
use super::*;
use crate::{
    engine::{Filter, Mode, Partition},
    schema::{Key, MAX_ROWS},
};
use sqlparser::ast::{
    Expr, GroupByExpr, JoinConstraint, JoinOperator, LimitClause, OrderByKind, Query, SetExpr,
    TableFactor,
};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

struct Compound {
    left: Box<Select>,
    right: Box<Select>,
    op: ast::SetOperator,
    all: bool,
}
pub(super) struct Select {
    set: Option<Compound>,
    calculated: projection::Computed,
    sources: Vec<Source>,
    nested: Vec<Arc<Table>>,
    definitions: bool,
    sizes: bool,
    projection: Output,
    selection: Option<Term>,
    by: Vec<Term>,
    having: Option<Term>,
    orders: Vec<Order>,
    distinct: bool,
    limit: Option<Term>,
    offset: Option<Term>,
    aggregate: bool,
    values: Vec<Vec<Term>>,
}
struct Source {
    derived: Option<Box<Select>>,
    table: Arc<Table>,
    join: Join,
}

/// Ordinary and correlated SELECTs use the same join predicates, null
/// extension and result accounting. Inputs have already passed placement.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Join {
    extend: Option<usize>,
    condition: Option<Term>,
}

impl Join {
    pub(super) fn bind(b: &mut Binder, op: &JoinOperator, width: usize) -> Result<Self> {
        let (extend, constraint) = match op {
            JoinOperator::Inner(c) | JoinOperator::Join(c) | JoinOperator::CrossJoin(c) => {
                (None, c)
            }
            JoinOperator::Left(c) | JoinOperator::LeftOuter(c) => (Some(width), c),
            _ => return Err(Fault::unsupported("join type")),
        };
        let condition = match constraint {
            JoinConstraint::None => None,
            JoinConstraint::On(e) => b.predicate(Some(e))?,
            _ => return Err(Fault::unsupported("use JOIN ... ON")),
        };
        Ok(Self { extend, condition })
    }

    pub(super) fn apply(
        &self,
        ctx: &Eval<'_>,
        left: Vec<Arc<Row>>,
        right: &[Arc<Row>],
        limit: usize,
    ) -> Result<Vec<Arc<Row>>> {
        if left.len().saturating_mul(right.len()) > limit {
            return Err(Fault::too_large());
        }
        let mut joined = Vec::new();
        let mut bytes = 0;
        let mut append = |row: Row| -> Result<()> {
            bytes += row
                .iter()
                .map(|v| v.as_ref().map_or(4, |s| s.len() + 4))
                .sum::<usize>();
            if bytes > MAX_RESULT {
                return Err(Fault::too_large());
            }
            joined.push(Arc::new(row));
            Ok(())
        };
        for row in left {
            let mut found = false;
            for other in right {
                let pair = row.iter().chain(other.iter()).cloned().collect::<Row>();
                if let Some(condition) = &self.condition
                    && !condition.test(ctx, &pair)?
                {
                    continue;
                }
                append(pair)?;
                found = true;
            }
            if !found && let Some(width) = self.extend {
                let mut unmatched = row.as_ref().clone();
                unmatched.resize(unmatched.len() + width, None);
                append(unmatched)?;
            }
        }
        Ok(joined)
    }
}

struct Order {
    value: Term,
    ascending: bool,
    nulls_first: bool,
}

pub(super) fn source_name(factor: &TableFactor) -> Result<(String, String)> {
    match factor {
        TableFactor::Table {
            name: n,
            alias,
            args: None,
            with_hints,
            version: None,
            with_ordinality: false,
            partitions,
            json_path: None,
            sample: None,
            index_hints,
        } if with_hints.is_empty() && partitions.is_empty() && index_hints.is_empty() => {
            let relation = name(n)?;
            if alias.as_ref().is_some_and(|a| !a.columns.is_empty()) {
                return Err(Fault::unsupported("table column aliases"));
            }
            let prefix = alias
                .as_ref()
                .map(|a| ident(&a.name))
                .unwrap_or_else(|| relation.rsplit('.').next().unwrap_or(&relation).into());
            Ok((relation, prefix))
        }
        _ => Err(Fault::unsupported("table source")),
    }
}
async fn source(
    session: &Session,
    b: &mut Binder,
    factor: &TableFactor,
    aliases: &mut HashSet<String>,
) -> Result<Source> {
    let (alias, table, derived) = if let TableFactor::Derived {
        lateral: false,
        subquery,
        alias,
    } = factor
    {
        let mut inner = Binder {
            params: b.params.clone(),
            ..Binder::default()
        };
        let (plan, fields) = Box::pin(Select::bind(session, subquery, &mut inner)).await?;
        b.params = inner.params;
        let name = alias
            .as_ref()
            .map(|a| ident(&a.name))
            .unwrap_or_else(|| format!("*select*{}", aliases.len()));
        let renames = alias
            .as_ref()
            .map(|a| a.columns.as_slice())
            .unwrap_or_default();
        if renames.len() > fields.len() || renames.iter().any(|arg| arg.data_type.is_some()) {
            return Err(Fault::syntax("invalid derived table aliases"));
        }
        let columns = fields
            .into_iter()
            .enumerate()
            .map(|(i, field)| crate::schema::Column {
                name: renames
                    .get(i)
                    .map(|arg| ident(&arg.name))
                    .unwrap_or(field.name),
                kind: field.kind,
                nullable: true,
                default: None,
            })
            .collect();
        let table = Table {
            name: name.clone(),
            columns,
            primary_key: vec![],
            shards: 1,
            shard_by: None,
            exclude: vec![],
        };
        (name, Arc::new(table), Some(Box::new(plan)))
    } else {
        let (name, alias) = source_name(factor)?;
        (alias, session.schema(&name).await?, None)
    };
    if !aliases.insert(alias.clone()) {
        return Err(Fault::new("42712", "duplicate source alias"));
    }
    b.add(&table, &alias);
    Ok(Source {
        table,
        derived,
        join: Join::default(),
    })
}

fn ordinal(e: &Expr, columns: &Output) -> Result<Option<Term>> {
    if let Expr::Value(v) = e
        && let ast::Value::Number(n, _) = &v.value
    {
        let value = n
            .parse::<usize>()
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| columns.get(i));
        return Ok(Some(
            value
                .ok_or_else(|| Fault::new("42P10", "output column number out of range"))?
                .1
                .clone(),
        ));
    }
    Ok(None)
}
fn bound_limit(b: &mut Binder, e: &Expr) -> Result<Term> {
    let t = b.bind(e, Some(Kind::Bigint))?;
    if !t.local() {
        return Err(Fault::invalid("LIMIT and OFFSET cannot reference columns"));
    }
    Ok(t.cast(Kind::Bigint))
}
fn check_query(q: &Query) -> Result<()> {
    if q.with.is_some()
        || q.fetch.is_some()
        || !q.locks.is_empty()
        || q.for_clause.is_some()
        || q.settings.is_some()
        || q.format_clause.is_some()
        || !q.pipe_operators.is_empty()
    {
        return Err(Fault::unsupported("query modifier"));
    }
    Ok(())
}
impl Select {
    pub(super) async fn bind(
        session: &Session,
        q: &Query,
        b: &mut Binder,
    ) -> Result<(Self, Vec<Field>)> {
        check_query(q)?;
        if !matches!(q.body.as_ref(), SetExpr::SetOperation { .. }) {
            super::subquery::preload(session, q, b).await?;
        }
        let mut set = None;
        let mut calculated = projection::Computed::default();
        let (limit, offset) = match &q.limit_clause {
            None => (None, None),
            Some(LimitClause::LimitOffset {
                limit,
                offset,
                limit_by,
            }) if limit_by.is_empty() => (
                limit.as_ref().map(|e| bound_limit(b, e)).transpose()?,
                offset
                    .as_ref()
                    .map(|e| bound_limit(b, &e.value))
                    .transpose()?,
            ),
            _ => return Err(Fault::unsupported("LIMIT syntax")),
        };
        let (mut sources, mut values, mut by) = (vec![], vec![], vec![]);
        let (projection, selection, having, distinct) = match q.body.as_ref() {
            SetExpr::SetOperation {
                op,
                left,
                right,
                set_quantifier,
            } => {
                let all = match set_quantifier {
                    ast::SetQuantifier::All => true,
                    ast::SetQuantifier::None | ast::SetQuantifier::Distinct => false,
                    _ => return Err(Fault::unsupported("set operation by name")),
                };
                let part = |body: &SetExpr| -> Query {
                    if let SetExpr::Query(q) = body {
                        return q.as_ref().clone();
                    }
                    let mut child = q.clone();
                    child.order_by = None;
                    child.limit_clause = None;
                    child.body = Box::new(body.clone());
                    child
                };
                let mut branch = Binder {
                    params: b.params.clone(),
                    ..Binder::default()
                };
                let (left, l) = Box::pin(Self::bind(session, &part(left), &mut branch)).await?;
                let mut branch = Binder {
                    params: branch.params,
                    ..Binder::default()
                };
                let (right, r) = Box::pin(Self::bind(session, &part(right), &mut branch)).await?;
                b.params = branch.params;
                if l.len() != r.len() {
                    return Err(Fault::syntax("set operation requires equal column counts"));
                }
                let mut output = vec![];
                for (i, (mut field, other)) in l.into_iter().zip(r).enumerate() {
                    if field.kind != other.kind {
                        if matches!(left.projection[i].1.op, Op::Constant(None)) {
                            field.kind = other.kind;
                        } else if !matches!(right.projection[i].1.op, Op::Constant(None)) {
                            return Err(Fault::new("42804", "set operation column types differ"));
                        }
                    }
                    let kind = field.kind;
                    output.push((
                        field,
                        Term {
                            kind,
                            op: Op::Column(i),
                        },
                    ));
                }
                set = Some(Compound {
                    op: *op,
                    all,
                    left: Box::new(left),
                    right: Box::new(right),
                });
                (output, None, None, false)
            }
            SetExpr::Select(s) => {
                if s.into.is_some()
                    || s.top.is_some()
                    || s.exclude.is_some()
                    || s.prewhere.is_some()
                    || !s.cluster_by.is_empty()
                    || !s.sort_by.is_empty()
                    || !s.lateral_views.is_empty()
                    || !s.distribute_by.is_empty()
                    || !s.named_window.is_empty()
                    || s.qualify.is_some()
                    || s.connect_by.is_some()
                    || s.value_table_mode.is_some()
                    || matches!(s.distinct, Some(ast::Distinct::On(_)))
                {
                    return Err(Fault::unsupported("SELECT modifier"));
                }
                let mut aliases = HashSet::new();
                for from in &s.from {
                    sources.push(source(session, b, &from.relation, &mut aliases).await?);
                    for join in &from.joins {
                        let mut input = source(session, b, &join.relation, &mut aliases).await?;
                        input.join = Join::bind(b, &join.join_operator, input.table.columns.len())?;
                        sources.push(input);
                    }
                }
                if sources.len() > 16 {
                    return Err(Fault::too_large());
                }
                let projection = calculated.bind(b, &s.projection)?;
                let selection = b.predicate(s.selection.as_ref())?;
                let GroupByExpr::Expressions(group, modifiers) = &s.group_by else {
                    return Err(Fault::unsupported("GROUP BY ALL"));
                };
                if !modifiers.is_empty() {
                    return Err(Fault::unsupported("GROUP BY modifier"));
                }
                for e in group {
                    let t = match ordinal(e, &projection)? {
                        Some(t) => t,
                        None => b.bind(e, None)?,
                    };
                    if t.aggregate() {
                        return Err(Fault::new("42803", "aggregate cannot be a grouping key"));
                    }
                    by.push(t)
                }
                let having = s
                    .having
                    .as_ref()
                    .map(|e| b.bind(e, Some(Kind::Boolean)))
                    .transpose()?;
                if having.as_ref().is_some_and(|h| h.kind != Kind::Boolean) {
                    return Err(Fault::new("42804", "expected boolean HAVING"));
                }
                (projection, selection, having, s.distinct.is_some())
            }
            SetExpr::Values(v) if !v.rows.is_empty() && v.rows.len() <= MAX_ROWS => {
                let mut projection = vec![];
                for row in &v.rows {
                    let mut terms = Vec::new();
                    for (i, arg) in row.iter().enumerate() {
                        let hint = projection.get(i).map(|p: &(Field, Term)| p.0.kind);
                        let term = b.bind(arg, hint)?;
                        if term.aggregate() {
                            return Err(Fault::new("42803", "aggregate in VALUES"));
                        }
                        if values.is_empty() {
                            projection.push((
                                Field {
                                    name: format!("column{}", i + 1),
                                    kind: term.kind,
                                },
                                Term {
                                    kind: term.kind,
                                    op: Op::Column(i),
                                },
                            ));
                        }
                        terms.push(
                            term.cast(
                                projection
                                    .get(i)
                                    .ok_or_else(|| Fault::syntax("VALUES dimensions differ"))?
                                    .0
                                    .kind,
                            ),
                        );
                    }
                    if terms.len() != projection.len() {
                        return Err(Fault::syntax("VALUES dimensions differ"));
                    }
                    values.push(terms)
                }
                (projection, None, None, false)
            }
            _ => return Err(Fault::unsupported("query body")),
        };
        let mut orders = vec![];
        if let Some(order) = &q.order_by {
            let OrderByKind::Expressions(items) = &order.kind else {
                return Err(Fault::unsupported("ORDER BY ALL"));
            };
            for item in items {
                if item.with_fill.is_some() || order.interpolate.is_some() {
                    return Err(Fault::unsupported("ORDER BY modifier"));
                }
                let alias = if let Expr::Identifier(n) = &item.expr {
                    projection
                        .iter()
                        .find(|(field, _)| field.name == ident(n))
                        .map(|(_, term)| term.clone())
                } else {
                    None
                };
                let value = match ordinal(&item.expr, &projection)?.or(alias) {
                    Some(t) => t,
                    None => b.bind(&item.expr, None)?,
                };
                if distinct && !projection.iter().any(|(_, t)| t == &value) {
                    return Err(Fault::new(
                        "42P10",
                        "ORDER BY must appear in SELECT DISTINCT",
                    ));
                }
                let ascending = item.options.asc.unwrap_or(true);
                orders.push(Order {
                    value,
                    ascending,
                    nulls_first: item.options.nulls_first.unwrap_or(!ascending),
                });
            }
        }
        let exprs = || {
            projection
                .iter()
                .map(|(_, e)| e)
                .chain(orders.iter().map(|o| &o.value))
                .chain(having.iter())
        };
        let aggregate = !by.is_empty() || having.is_some() || exprs().any(Term::aggregate);
        if aggregate && calculated.active() {
            return Err(Fault::unsupported(
                "use a derived table for aggregate window inputs",
            ));
        }
        if aggregate && exprs().any(|e| !e.grouped(&by)) {
            return Err(Fault::new("42803", "column must be grouped or aggregated"));
        }
        let fields = projection.iter().map(|(f, _)| f.clone()).collect();
        Ok((
            Self {
                set,
                calculated,
                sources,
                nested: b.known.values().cloned().collect(),
                definitions: b.definitions,
                sizes: b.sizes,
                projection,
                selection,
                by,
                having,
                orders,
                distinct,
                limit,
                offset,
                aggregate,
                values,
            },
            fields,
        ))
    }
}
fn compare(orders: &[Order], a: &Row, b: &Row) -> Ordering {
    for ((l, r), order) in a.iter().zip(b).zip(orders) {
        let result = match (l, r) {
            (Some(x), Some(y)) => {
                let cmp = order.value.kind.compare(x, y);
                if order.ascending { cmp } else { cmp.reverse() }
            }
            (None, None) => Ordering::Equal,
            _ if l.is_none() == order.nulls_first => Ordering::Less,
            _ => Ordering::Greater,
        };
        if result != Ordering::Equal {
            return result;
        }
    }
    Ordering::Equal
}
fn window(term: Option<&Term>, ctx: &Eval<'_>, default: usize) -> Result<usize> {
    let value = term.map(|t| t.eval(ctx, &[], None)).transpose()?.flatten();
    value.map_or(Ok(default), |n| {
        n.parse::<usize>()
            .map_err(|_| Fault::new("2201W", "negative or oversized limit/offset"))
    })
}
pub(super) fn projected(
    exprs: &Output,
    ctx: &Eval<'_>,
    row: &[Cell],
    group: Option<&[Arc<Row>]>,
) -> Result<Row> {
    exprs.iter().map(|(_, e)| e.eval(ctx, row, group)).collect()
}
impl Session {
    pub(super) async fn view(
        &mut self,
        t: Arc<Table>,
        filter: Filter,
        limit: usize,
    ) -> Result<Vec<Partition>> {
        if catalog::schema(&t.name).is_some() {
            let rows = catalog::rows(self, &t)
                .await?
                .into_iter()
                .filter(|row| filter.iter().all(|(i, v)| row[*i] == *v))
                .take(limit)
                .collect();
            return Ok(vec![Partition {
                group: 1,
                revision: 0,
                rows,
            }]);
        }
        let created = self
            .pending
            .as_ref()
            .is_some_and(|p| p.create.contains_key(&t.name));
        let mut parts = if created {
            vec![Partition {
                group: 1,
                revision: self.db.revision(1).await?,
                rows: vec![],
            }]
        } else {
            self.db
                .select(
                    t.clone(),
                    filter.clone(),
                    if self.pending.is_some() {
                        usize::MAX
                    } else {
                        limit
                    },
                )
                .await?
        };
        if let Some(tx) = self.pending.as_mut() {
            for part in &mut parts {
                tx.observe(part.group, part.revision)?;
                if tx.batches.iter().any(|b| b.table == t.name) {
                    let mut map = HashMap::<Key, Arc<Row>>::new();
                    for row in part.rows.drain(..) {
                        map.insert(t.key(&row)?, row);
                    }
                    for batch in tx.batches.iter().filter(|b| b.table == t.name) {
                        for row in &batch.rows {
                            let key = t.key(row)?;
                            if batch.mode == Mode::Delete
                                || !filter.iter().all(|(i, v)| row[*i] == *v)
                            {
                                map.remove(&key);
                            } else {
                                map.insert(key, row.clone());
                            }
                        }
                    }
                    part.rows = map.into_values().collect();
                }
            }
        }
        Ok(parts)
    }
    pub(super) async fn query(
        &mut self,
        plan: &Select,
        ctx: &Eval<'_>,
        fields: &[Field],
    ) -> Result<QueryResult> {
        self.query_inner(plan, ctx, fields, &mut Cursor::new())
            .await
    }
    async fn query_inner(
        &mut self,
        plan: &Select,
        ctx: &Eval<'_>,
        fields: &[Field],
        observations: &mut Cursor,
    ) -> Result<QueryResult> {
        let mut settings = ctx.clone();
        if plan.definitions {
            settings.relations.insert(
                "atoll_definitions".into(),
                catalog::definitions(self).await?,
            );
        }
        if plan.sizes {
            settings
                .relations
                .insert("atoll_sizes".into(), catalog::sizes(self).await?);
        }
        for table in &plan.nested {
            let mut rows = vec![];
            for part in self.view(table.clone(), vec![], usize::MAX).await? {
                if catalog::schema(&table.name).is_none()
                    && observations
                        .insert(part.group, part.revision)
                        .is_some_and(|v| v != part.revision)
                {
                    return Err(Fault::conflict());
                }
                rows.extend(part.rows);
            }
            settings.relations.insert(table.name.clone(), rows);
        }
        let ctx = &settings;
        let limit = window(plan.limit.as_ref(), ctx, usize::MAX)?;
        let offset = window(plan.offset.as_ref(), ctx, 0)?;
        let mut filter = vec![];
        if plan.sources.len() == 1
            && let Some(condition) = &plan.selection
        {
            condition.filters(ctx, &mut filter)?
        }
        let can_limit = !plan.calculated.active()
            && !plan.aggregate
            && plan.sources.len() == 1
            && plan.orders.is_empty()
            && !plan.distinct
            && plan.selection.is_none();
        let mut rows = Vec::new();
        for (i, source) in plan.sources.iter().enumerate() {
            let mut right = Vec::new();
            if let Some(derived) = &source.derived {
                let fields = derived
                    .projection
                    .iter()
                    .map(|(f, _)| f.clone())
                    .collect::<Vec<_>>();
                let result =
                    Box::pin(self.query_inner(derived, ctx, &fields, observations)).await?;
                right.extend(result.rows.into_iter().map(Arc::new));
            } else {
                let parts = self
                    .view(
                        source.table.clone(),
                        filter.clone(),
                        if can_limit {
                            limit.saturating_add(offset)
                        } else {
                            usize::MAX
                        },
                    )
                    .await?;
                for p in parts {
                    if catalog::schema(&source.table.name).is_none()
                        && observations
                            .insert(p.group, p.revision)
                            .is_some_and(|v| v != p.revision)
                    {
                        return Err(Fault::conflict());
                    }
                    right.extend(p.rows);
                }
            }
            if i == 0 {
                rows = right;
                continue;
            }
            rows = source.join.apply(ctx, rows, &right, 2_000_000)?;
        }
        if let Some(combined) = &plan.set {
            let l = Box::pin(self.query_inner(&combined.left, ctx, fields, observations))
                .await?
                .rows;
            let r = Box::pin(self.query_inner(&combined.right, ctx, fields, observations))
                .await?
                .rows;
            use ast::SetOperator;
            let mut seen = HashSet::new();
            if combined.op == SetOperator::Union {
                for row in l.into_iter().chain(r) {
                    if combined.all || seen.insert(row.clone()) {
                        rows.push(Arc::new(row))
                    }
                }
            } else {
                let mut counts = HashMap::new();
                for row in r {
                    *counts.entry(row).or_insert(0usize) += 1;
                }
                for row in l {
                    if !combined.all && !seen.insert(row.clone()) {
                        continue;
                    }
                    let found = counts.get_mut(&row).is_some_and(|n| {
                        if *n > 0 {
                            *n -= 1;
                            true
                        } else {
                            false
                        }
                    });
                    if (combined.op == SetOperator::Intersect) == found {
                        rows.push(Arc::new(row))
                    }
                }
            }
        } else if plan.sources.is_empty() {
            if plan.values.is_empty() {
                rows.push(Arc::new(vec![]))
            }
            for values in &plan.values {
                rows.push(Arc::new(
                    values
                        .iter()
                        .map(|v| v.eval(ctx, &[], None))
                        .collect::<Result<Vec<_>>>()?,
                ));
            }
            for (_, term) in &plan.projection {
                if let Op::Call(name, args) = &term.op
                    && name == "pg_sleep"
                    && let Some(n) = args[0].eval(ctx, &[], None)?
                {
                    let duration = n
                        .parse::<f64>()
                        .ok()
                        .filter(|s| (0.0..=120.0).contains(s))
                        .ok_or_else(|| Fault::invalid("sleep duration must be 0..120 seconds"))?;
                    tokio::time::sleep(Duration::from_secs_f64(duration)).await;
                }
            }
        }
        if plan.calculated.active() {
            if let Some(selection) = &plan.selection {
                let mut accepted = Vec::new();
                for row in rows {
                    if selection.test(ctx, &row)? {
                        accepted.push(row);
                    }
                }
                rows = accepted;
            }
            plan.calculated.evaluate(ctx, &mut rows)?;
        }
        let mut groups = HashMap::<Row, Vec<Arc<Row>>>::new();
        if plan.aggregate && plan.by.is_empty() {
            groups.insert(vec![], vec![]);
        }
        let mut results = Vec::new();
        let mut unique = HashSet::new();
        let mut bytes = 0;
        let mut emit = |row: &[Cell], group: Option<&[Arc<Row>]>| -> Result<()> {
            if let Some(h) = &plan.having
                && h.eval(ctx, row, group)?.as_deref() != Some("true")
            {
                return Ok(());
            }
            let output = projected(&plan.projection, ctx, row, group)?;
            if plan.distinct && !unique.insert(output.clone()) {
                return Ok(());
            }
            let order = plan
                .orders
                .iter()
                .map(|o| o.value.eval(ctx, row, group))
                .collect::<Result<Row>>()?;
            bytes += output
                .iter()
                .chain(order.iter())
                .map(|v| v.as_ref().map_or(4, |s| s.len() + 4))
                .sum::<usize>();
            if bytes > MAX_RESULT {
                return Err(Fault::too_large());
            }
            results.push((output, order));
            Ok(())
        };
        for (i, row) in rows.into_iter().enumerate() {
            if i % 512 == 0 {
                tokio::task::yield_now().await;
            }
            if !plan.calculated.active()
                && let Some(condition) = &plan.selection
                && !condition.test(ctx, &row)?
            {
                continue;
            }
            if plan.aggregate {
                let key = plan
                    .by
                    .iter()
                    .map(|e| e.eval(ctx, &row, None))
                    .collect::<Result<Row>>()?;
                groups.entry(key).or_default().push(row);
            } else {
                emit(&row, None)?
            }
        }
        for group in groups.values() {
            let first = group.first().map(|r| r.as_slice()).unwrap_or_default();
            emit(first, Some(group))?;
        }
        if !plan.orders.is_empty() {
            results.sort_by(|a, b| compare(&plan.orders, &a.1, &b.1));
        }
        let rows = results
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|(row, _)| row)
            .collect::<Vec<_>>();
        Ok(QueryResult {
            tag: format!("SELECT {}", rows.len()),
            affected: rows.len() as u64,
            fields: fields.to_vec(),
            rows,
        })
    }
}
