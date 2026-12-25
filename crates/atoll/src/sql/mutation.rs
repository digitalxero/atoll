use super::*;
use super::{
    expr::Binder,
    query::{projected, source_name},
};
use crate::{
    engine::Mode,
    schema::{Key, MAX_ROWS},
};
use sqlparser::ast::{
    Assignment, AssignmentTarget, ConflictTarget, Expr, FromTable, OnConflictAction, OnInsert,
    SetExpr, TableObject,
};
use std::collections::{HashMap, HashSet};

pub(super) struct Mutation {
    table: Arc<Table>,
    action: Change,
    returning: Output,
}
enum Change {
    Insert {
        rows: Vec<Vec<(usize, Term)>>,
        conflict: Option<Conflict>,
    },
    Update {
        set: Vec<(usize, Term)>,
        selection: Option<Term>,
    },
    Delete {
        selection: Option<Term>,
    },
}
enum Conflict {
    Skip,
    Replace(Vec<(usize, Term)>, Option<Term>),
}
fn assignments(table: &Table, b: &mut Binder, set: &[Assignment]) -> Result<Vec<(usize, Term)>> {
    let mut seen = HashSet::new();
    let mut assignments = Vec::new();
    for a in set {
        let AssignmentTarget::ColumnName(n) = &a.target else {
            return Err(Fault::unsupported("tuple assignment"));
        };
        let name = name(n)?;
        if table.primary_key.contains(&name) {
            return Err(Fault::unsupported(
                "primary and placement keys are immutable",
            ));
        }
        let i = table.index(&name)?;
        if !seen.insert(i) {
            return Err(Fault::new("42701", "duplicate assignment"));
        }
        let kind = table.columns[i].kind;
        let term = b.bind(&a.value, Some(kind))?.cast(kind);
        if term.aggregate() {
            return Err(Fault::new("42803", "aggregate in assignment"));
        }
        assignments.push((i, term));
    }
    Ok(assignments)
}
fn insert_args(
    t: &Table,
    columns: &[usize],
    args: &[Expr],
    b: &mut Binder,
) -> Result<Vec<(usize, Term)>> {
    if args.len() != columns.len() {
        return Err(Fault::syntax("INSERT column and value counts differ"));
    }
    let mut row = vec![];
    for (i, expr) in columns.iter().copied().zip(args) {
        if matches!(expr,Expr::Identifier(n) if n.quote_style.is_none()&&ident(n)=="default") {
            continue;
        }
        let kind = t.columns[i].kind;
        let term = b.bind(expr, Some(kind))?.cast(kind);
        if !term.local() {
            return Err(Fault::unsupported(
                "INSERT expression must be independent of stored rows",
            ));
        }
        row.push((i, term));
    }
    Ok(row)
}
impl Mutation {
    pub(super) async fn bind(
        s: &Session,
        stmt: &Statement,
        b: &mut Binder,
    ) -> Result<(Self, Vec<Field>)> {
        let (t, action, returning) = match stmt {
            Statement::Insert(insert) => {
                if insert.or.is_some()
                    || insert.ignore
                    || insert.overwrite
                    || insert.replace_into
                    || !insert.assignments.is_empty()
                    || insert.insert_alias.is_some()
                    || insert.partitioned.is_some()
                    || insert.settings.is_some()
                    || insert.format_clause.is_some()
                {
                    return Err(Fault::unsupported("INSERT options"));
                }
                let TableObject::TableName(n) = &insert.table else {
                    return Err(Fault::unsupported("INSERT target"));
                };
                let t = s.schema(&name(n)?).await?;
                let columns = bind::indices(&t, &insert.columns)?;
                let mut rows = Vec::new();
                if let Some(q) = insert.source.as_deref() {
                    if q.with.is_some()
                        || q.order_by.is_some()
                        || q.limit_clause.is_some()
                        || q.fetch.is_some()
                        || !q.locks.is_empty()
                    {
                        return Err(Fault::unsupported("INSERT query modifier"));
                    }
                    let SetExpr::Values(v) = q.body.as_ref() else {
                        return Err(Fault::unsupported("use VALUES or COPY"));
                    };
                    if v.rows.len() > MAX_ROWS {
                        return Err(Fault::too_large());
                    }
                    for args in &v.rows {
                        rows.push(insert_args(&t, &columns, args, b)?)
                    }
                } else {
                    rows.push(vec![])
                }
                b.add(
                    &t,
                    &insert
                        .table_alias
                        .as_ref()
                        .map(ident)
                        .unwrap_or_else(|| t.name.clone()),
                );
                let conflict = match &insert.on {
                    None => None,
                    Some(OnInsert::OnConflict(on)) => {
                        if let Some(target) = &on.conflict_target {
                            let ConflictTarget::Columns(cols) = target else {
                                return Err(Fault::unsupported("conflict target"));
                            };
                            let mut keys = cols.iter().map(ident).collect::<Vec<_>>();
                            keys.sort();
                            let mut pk = t.primary_key.clone();
                            pk.sort();
                            if keys != pk {
                                return Err(Fault::new(
                                    "42P10",
                                    "ON CONFLICT must use the primary key",
                                ));
                            }
                        }
                        Some(match &on.action {
                            OnConflictAction::DoNothing => Conflict::Skip,
                            OnConflictAction::DoUpdate(update) => {
                                if on.conflict_target.is_none() {
                                    return Err(Fault::syntax(
                                        "ON CONFLICT DO UPDATE requires a key",
                                    ));
                                }
                                b.add(&t, "excluded");
                                let set = assignments(&t, b, &update.assignments)?;
                                let condition = b.predicate(update.selection.as_ref())?;
                                b.columns.truncate(t.columns.len());
                                Conflict::Replace(set, condition)
                            }
                        })
                    }
                    _ => return Err(Fault::unsupported("ON INSERT")),
                };
                (t, Change::Insert { rows, conflict }, &insert.returning)
            }
            Statement::Update {
                table,
                assignments: set,
                from: None,
                selection,
                returning,
                or: None,
                limit: None,
            } if table.joins.is_empty() => {
                let (n, alias) = source_name(&table.relation)?;
                let t = s.schema(&n).await?;
                b.add(&t, &alias);
                let set = assignments(&t, b, set)?;
                let selection = b.predicate(selection.as_ref())?;
                (t, Change::Update { set, selection }, returning)
            }
            Statement::Delete(delete)
                if delete.tables.is_empty()
                    && delete.using.is_none()
                    && delete.limit.is_none()
                    && delete.order_by.is_empty() =>
            {
                let (FromTable::WithFromKeyword(tables) | FromTable::WithoutKeyword(tables)) =
                    &delete.from;
                if tables.len() != 1 || !tables[0].joins.is_empty() {
                    return Err(Fault::unsupported("DELETE source"));
                }
                let (n, alias) = source_name(&tables[0].relation)?;
                let t = s.schema(&n).await?;
                b.add(&t, &alias);
                (
                    t,
                    Change::Delete {
                        selection: b.predicate(delete.selection.as_ref())?,
                    },
                    &delete.returning,
                )
            }
            _ => return Err(Fault::unsupported("write syntax")),
        };
        if catalog::schema(&t.name).is_some() {
            return Err(read_only());
        }
        let returning = b.project(returning.as_deref().unwrap_or_default())?;
        if returning.iter().any(|(_, t)| t.aggregate()) {
            return Err(Fault::new("42803", "aggregate in RETURNING"));
        }
        let fields = returning.iter().map(|(f, _)| f.clone()).collect();
        Ok((
            Self {
                table: t,
                action,
                returning,
            },
            fields,
        ))
    }
}
struct Modification {
    group: u64,
    revision: Option<u64>,
    plain_insert: bool,
    mode: Mode,
    rows: Vec<Arc<Row>>,
    output: Vec<Arc<Row>>,
}
impl Session {
    async fn inserts(
        &self,
        table: &Arc<Table>,
        incoming: Vec<Arc<Row>>,
        conflict: Option<&Conflict>,
        ctx: &Eval<'_>,
    ) -> Result<Modification> {
        let mut group = None;
        let mut keys = Vec::with_capacity(incoming.len());
        for row in &incoming {
            table.validate_row(row, false)?;
            let target = self.db.target(table, row)?;
            if group.replace(target).is_some_and(|id| id != target) {
                return Err(cross_group());
            }
            keys.push(table.key(row)?);
        }
        let group = group.ok_or_else(|| Fault::invalid("no input rows"))?;
        if self.pending.is_none() && conflict.is_none() {
            return Ok(Modification {
                group,
                revision: None,
                plain_insert: true,
                mode: Mode::Insert,
                output: incoming.clone(),
                rows: incoming,
            });
        }
        let mut existing = HashMap::<Key, Arc<Row>>::new();
        let created = self
            .pending
            .as_ref()
            .is_some_and(|p| p.create.contains_key(&table.name));
        let revision = if created {
            self.db.revision(group).await?
        } else {
            let selected = self.db.lookup(table.clone(), group, keys.clone()).await?;
            for row in selected.rows {
                existing.insert(table.key(&row)?, row);
            }
            selected.revision
        };
        if let Some(tx) = &self.pending {
            for b in tx.batches.iter().filter(|b| b.table == table.name) {
                for row in &b.rows {
                    let key = table.key(row)?;
                    if b.mode == Mode::Delete {
                        existing.remove(&key);
                    } else {
                        existing.insert(key, row.clone());
                    }
                }
            }
        }
        let mut touched = HashSet::new();
        let mut rows = Vec::new();
        for (row, key) in incoming.into_iter().zip(keys) {
            if !touched.insert(key.clone()) {
                match conflict {
                    Some(Conflict::Skip) => continue,
                    Some(Conflict::Replace(..)) => {
                        return Err(Fault::new("21000", "ON CONFLICT cannot affect a row twice"));
                    }
                    None => return Err(Fault::new("23505", "duplicate primary key")),
                }
            }
            if let Some(old) = existing.get(&key) {
                match conflict {
                    None => return Err(Fault::new("23505", "duplicate primary key")),
                    Some(Conflict::Skip) => continue,
                    Some(Conflict::Replace(set, condition)) => {
                        let both = old.iter().chain(row.iter()).cloned().collect::<Row>();
                        if let Some(test) = condition
                            && !test.test(ctx, &both)?
                        {
                            continue;
                        }
                        let mut next = old.as_ref().clone();
                        for (i, value) in set {
                            next[*i] = value.eval(ctx, &both, None)?;
                        }
                        table.validate_row(&next, false)?;
                        rows.push(Arc::new(next));
                    }
                }
            } else {
                rows.push(row);
            }
        }
        let mode = if matches!(conflict, Some(Conflict::Replace(..))) {
            Mode::Upsert
        } else {
            Mode::Insert
        };
        Ok(Modification {
            group,
            revision: Some(revision),
            plain_insert: conflict.is_none(),
            mode,
            output: rows.clone(),
            rows,
        })
    }
    async fn stage(&mut self, t: &Arc<Table>, change: Modification) -> Result<u64> {
        let n = change.rows.len();
        if let Some(tx) = self.pending.as_mut() {
            // Even ON CONFLICT DO NOTHING with zero affected rows made a
            // decision based on existing keys. Keep that read dependency.
            let first = tx.observed.is_empty();
            tx.observe(change.group, change.revision.ok_or_else(Fault::internal)?)?;
            if first && change.plain_insert {
                tx.only_insert = Some(t.clone());
            }
        }
        if n == 0 {
            return Ok(0);
        }
        if n > MAX_ROWS {
            return Err(Fault::too_large());
        }
        let batch = Batch {
            table: t.name.clone(),
            mode: change.mode,
            rows: change.rows,
        };
        if let Some(tx) = self.pending.as_mut() {
            if tx.observed.len() != 1 {
                return Err(cross_group());
            }
            let bytes = postcard::to_stdvec(&batch)
                .map_err(|_| Fault::internal())?
                .len();
            if tx.bytes + bytes > MAX_COMMAND
                || tx.batches.len() >= 1024
                || n + tx.batches.iter().map(|b| b.rows.len()).sum::<usize>() > MAX_ROWS
            {
                return Err(Fault::too_large());
            }
            tx.bytes += bytes;
            tx.batches.push(batch);
        } else {
            let tx = if change.plain_insert {
                self.insert_transaction(t.clone(), batch)
            } else {
                Transaction {
                    id: Uuid::new_v4(),
                    expect: change.revision,
                    action: Action::Apply(vec![batch]),
                }
            };
            let receipt = self.db.commit(tx).await?;
            if receipt.group != change.group || receipt.affected != n as u64 {
                return Err(Fault::internal());
            }
        }
        Ok(n as u64)
    }
    pub(super) async fn change(
        &mut self,
        plan: &Mutation,
        ctx: &Eval<'_>,
        fields: &[Field],
    ) -> Result<QueryResult> {
        self.writable()?;
        let table = &plan.table;
        let (tag, change) = match &plan.action {
            Change::Insert { rows, conflict } => {
                let mut incoming = Vec::with_capacity(rows.len());
                for args in rows {
                    let mut row = table.defaults();
                    for (i, value) in args {
                        row[*i] = value.eval(ctx, &[], None)?;
                    }
                    incoming.push(Arc::new(row));
                }
                (
                    "INSERT 0",
                    Some(
                        self.inserts(table, incoming, conflict.as_ref(), ctx)
                            .await?,
                    ),
                )
            }
            Change::Update { selection, .. } | Change::Delete { selection } => {
                let mut filter = vec![];
                if let Some(condition) = selection {
                    condition.filters(ctx, &mut filter)?
                }
                let parts = self.view(table.clone(), filter, usize::MAX).await?;
                let update = if let Change::Update { set, .. } = &plan.action {
                    Some(set)
                } else {
                    None
                };
                let mode = if update.is_some() {
                    Mode::Update
                } else {
                    Mode::Delete
                };
                let mut changes: Option<Modification> = None;
                for part in parts {
                    for row in part.rows {
                        if let Some(test) = selection
                            && !test.test(ctx, &row)?
                        {
                            continue;
                        }
                        let changes = changes.get_or_insert_with(|| Modification {
                            group: part.group,
                            revision: Some(part.revision),
                            plain_insert: false,
                            mode,
                            rows: vec![],
                            output: vec![],
                        });
                        if changes.group != part.group {
                            return Err(cross_group());
                        }
                        if let Some(set) = update {
                            let mut next = row.as_ref().clone();
                            for (i, value) in set {
                                next[*i] = value.eval(ctx, &row, None)?;
                            }
                            table.validate_row(&next, false)?;
                            let next = Arc::new(next);
                            changes.rows.push(next.clone());
                            changes.output.push(next);
                        } else {
                            changes.rows.push(Arc::new(table.just_key(&row)));
                            changes.output.push(row);
                        }
                    }
                }
                (if update.is_some() { "UPDATE" } else { "DELETE" }, changes)
            }
        };
        let mut rows = vec![];
        let affected = if let Some(change) = change {
            if !plan.returning.is_empty() {
                for row in &change.output {
                    rows.push(projected(&plan.returning, ctx, row, None)?);
                }
                checked_result(fields, &rows)?;
            }
            self.stage(table, change).await?
        } else {
            0
        };
        Ok(QueryResult {
            tag: format!("{tag} {affected}"),
            fields: fields.to_vec(),
            rows,
            affected,
        })
    }
    pub async fn copy_in(&mut self, plan: &CopyPlan, rows: Vec<Arc<Row>>) -> Result<u64> {
        self.writable()?;
        if !plan.input {
            return Err(Fault::invalid("expected COPY FROM STDIN"));
        }
        if rows.is_empty() {
            return Ok(0);
        }
        let ctx = Eval {
            relations: Default::default(),
            args: &[],
            now: now(),
            user: &self.user,
            database: &self.database,
            pid: self.pid,
        };
        let change = self.inserts(&plan.table, rows, None, &ctx).await?;
        self.stage(&plan.table, change).await
    }
    pub async fn copy_out(&mut self, plan: &CopyPlan, params: &[Cell]) -> Result<Vec<Row>> {
        if plan.input {
            return Err(Fault::invalid("expected COPY TO STDOUT"));
        }
        if let Some(query) = &plan.query {
            let (user, database) = (self.user.clone(), self.database.clone());
            let ctx = Eval {
                relations: Default::default(),
                args: params,
                now: now(),
                user: &user,
                database: &database,
                pid: self.pid,
            };
            let fields = plan
                .table
                .columns
                .iter()
                .map(|c| Field {
                    name: c.name.clone(),
                    kind: c.kind,
                })
                .collect::<Vec<_>>();
            return Ok(self.query(query, &ctx, &fields).await?.rows);
        }
        let parts = self.view(plan.table.clone(), vec![], usize::MAX).await?;
        Ok(parts
            .into_iter()
            .flat_map(|p| p.rows)
            .map(|r| plan.columns.iter().map(|&i| r[i].clone()).collect())
            .collect())
    }
}
