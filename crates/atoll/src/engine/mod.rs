//! Public database operations. Every path, including SQL and changefeeds, uses
//! these placement and quorum checks. A peer can only address groups it hosts.
pub mod backup;
pub mod checksum;
mod replica;
pub mod state;
mod store;
mod transport;

use crate::{
    config::{GroupId, Layout, Node, Tls},
    error::{Fault, Result},
    schema::{Cell, MAX_RESULT, MAX_ROWS, Row, Table},
};
use futures::future::try_join_all;
use replica::Replica;
pub use replica::{Notice, Status};
use state::Machine;
pub use state::{Action, Batch, Event, Mode, Receipt, Transaction};
use std::{collections::BTreeMap, sync::Arc};
use tokio::{
    net::TcpListener,
    runtime::Handle,
    sync::{broadcast, watch},
};
pub use transport::Jobs;

pub type Cursor = BTreeMap<GroupId, u64>;
pub type Filter = Vec<(usize, Cell)>;
#[derive(Clone)]
pub struct Partition {
    pub group: GroupId,
    pub revision: u64,
    pub rows: Vec<Arc<Row>>,
}
pub struct FeedPart {
    pub group: GroupId,
    pub revision: u64,
    pub history: Vec<Arc<Event>>,
    pub initial: Vec<Arc<Row>>,
    pub incoming: broadcast::Receiver<Notice>,
}
pub struct Database {
    pub node: Arc<Node>,
    pub layout: Arc<Layout>,
    groups: BTreeMap<GroupId, replica::Handle>,
}

fn filtered(
    machine: &Machine,
    table: &Table,
    filter: &Filter,
    limit: usize,
) -> Result<Vec<Arc<Row>>> {
    let Some(rows) = machine.tables.get(&table.name) else {
        return Ok(vec![]);
    };
    if limit == 0 {
        return Ok(vec![]);
    }
    let matches = |row: &&Arc<Row>| filter.iter().all(|(i, val)| row[*i] == *val);
    if table
        .primary_key
        .iter()
        .all(|n| filter.iter().any(|(i, _)| &table.columns[*i].name == n))
    {
        let mut key = vec![None; table.columns.len()];
        for (i, v) in filter {
            key[*i] = v.clone();
        }
        return Ok(rows
            .get(&table.key(&key)?)
            .filter(matches)
            .cloned()
            .into_iter()
            .collect());
    }
    let mut result = Vec::new();
    let mut size = 0;
    for row in rows.values().filter(matches).take(limit) {
        size += row
            .iter()
            .map(|v| v.as_ref().map_or(1, |s| s.len() + 1))
            .sum::<usize>();
        if size > MAX_RESULT || result.len() >= MAX_ROWS * 16 {
            return Err(Fault::too_large());
        }
        result.push(row.clone());
    }
    Ok(result)
}
impl Database {
    pub async fn start(
        node: Arc<Node>,
        tls: &Tls,
        jobs: &mut Jobs,
        stop: watch::Receiver<bool>,
    ) -> anyhow::Result<Arc<Self>> {
        let socket = TcpListener::bind(node.listen(node.me().raft)).await?;
        let layout = Arc::new(Layout::build(&node.topology)?);
        let stores = tokio::task::spawn_blocking({
            let (node, layout) = (node.clone(), layout.clone());
            move || store::open_all(&node, &layout)
        })
        .await??;
        let mut groups = BTreeMap::new();
        let mut replicas = Vec::new();
        let mut inboxes = BTreeMap::new();
        for (group, store, machine) in stores {
            let id = group.id;
            let (replica, handle, inbox) =
                Replica::new(node.clone(), layout.clone(), group, store, machine)?;
            groups.insert(id, handle);
            inboxes.insert(id, inbox);
            replicas.push(replica);
        }
        let network = transport::Transport::start(
            jobs,
            node.clone(),
            layout.clone(),
            tls,
            socket,
            inboxes,
            stop.clone(),
        );
        for voter in replicas {
            let runtime = Handle::current();
            let (transport, stop) = (network.clone(), stop.clone());
            jobs.spawn_blocking(move || runtime.block_on(voter.run(transport, stop)));
        }
        Ok(Arc::new(Self {
            node,
            layout,
            groups,
        }))
    }
    pub fn status(&self) -> Vec<Status> {
        self.groups
            .values()
            .map(|h| h.status.borrow().clone())
            .collect()
    }
    pub async fn ready(&self) -> Result<()> {
        try_join_all(self.groups.values().map(|r| r.read(|_| Ok(())))).await?;
        Ok(())
    }
    fn group(&self, id: GroupId) -> Result<&replica::Handle> {
        self.groups.get(&id).ok_or_else(Fault::forbidden)
    }
    pub async fn checkpoint(&self) -> Result<Cursor> {
        let indices = try_join_all(
            self.groups
                .iter()
                .map(|(id, r)| async move { r.checkpoint().await.map(|i| (*id, i)) }),
        )
        .await?;
        Ok(indices.into_iter().collect())
    }
    pub async fn transfer(&self, id: GroupId, to: u64) -> Result<()> {
        self.group(id)?.transfer(to).await
    }
    pub async fn revision(&self, id: GroupId) -> Result<u64> {
        self.group(id)?.read(|m| Ok(m.revision)).await
    }
    pub async fn schema(&self, name: &str) -> Result<Arc<Table>> {
        if let Some(schema) = self.layout.schemas.get(name) {
            return Ok(schema.clone());
        }
        let name = name.to_owned();
        self.group(1)?
            .read(move |m| {
                m.dynamic
                    .get(&name)
                    .cloned()
                    .ok_or_else(Fault::unknown_table)
            })
            .await
    }
    pub async fn schemas(&self) -> Result<BTreeMap<String, Arc<Table>>> {
        let mut schemas = self.group(1)?.read(|m| Ok(m.dynamic.clone())).await?;
        schemas.extend(self.layout.schemas.clone());
        Ok(schemas)
    }
    /// Account for committed data only on the groups this peer can serve.
    pub(crate) async fn relation_sizes(&self) -> Result<BTreeMap<String, (u64, u64)>> {
        let parts = try_join_all(
            self.groups
                .values()
                .map(|group| group.read(|m| Ok(m.relation_sizes()))),
        )
        .await?;
        let mut sizes = BTreeMap::new();
        for part in parts {
            for (table, (rows, keys)) in part {
                let (data, index) = sizes.entry(table).or_insert((0, 0));
                *data += rows;
                *index += keys;
            }
        }
        Ok(sizes)
    }

    pub fn hosted(&self, name: &str) -> Vec<GroupId> {
        self.layout
            .for_table(name)
            .into_iter()
            .filter(|id| self.groups.contains_key(id))
            .collect()
    }
    /// Lower bounds for beginning a table-wide feed after a targeted read.
    /// SQL predicates or a residency rule may skip a group entirely. Preserve
    /// its pre-read watermark without adding a quorum dependency. The caller
    /// replaces each queried group's revision with the exact ReadIndex result.
    pub(crate) fn feed_positions(&self, name: &str) -> Cursor {
        self.hosted(name)
            .into_iter()
            .map(|id| (id, self.groups[&id].status.borrow().revision))
            .collect()
    }
    pub fn target(&self, table: &Table, row: &Row) -> Result<GroupId> {
        let id = self.layout.route(&table.name, row)?;
        self.group(id)?;
        Ok(id)
    }
    pub async fn validate(&self, tx: &Transaction) -> Result<GroupId> {
        if tx.id.is_nil() {
            return Err(Fault::invalid("nil request ID"));
        }
        let mut group = None;
        let mut checked = BTreeMap::new();
        let batches: &[Batch] = match &tx.action {
            Action::Apply(batches) => batches,
            Action::InsertIfSchema { schema, batch } => {
                if batch.mode != Mode::Insert
                    || self.layout.schemas.contains_key(&batch.table)
                    || self.schema(&batch.table).await?.as_ref() != schema.as_ref()
                {
                    return Err(Fault::conflict());
                }
                checked.insert(batch.table.clone(), schema.clone());
                std::slice::from_ref(batch)
            }
            Action::Schema {
                create,
                drop,
                batches,
            } => {
                if create.len() + drop.len() > 256 || create.is_empty() && drop.is_empty() {
                    return Err(Fault::invalid("invalid schema transaction"));
                }
                for schema in create {
                    schema.validate()?;
                    if !schema.exclude.is_empty()
                        || schema.shards != 1
                        || schema.shard_by.is_some()
                        || self.layout.schemas.contains_key(&schema.name)
                        || checked
                            .insert(schema.name.clone(), Arc::new(schema.clone()))
                            .is_some()
                    {
                        return Err(Fault::invalid("invalid or duplicate table"));
                    }
                }
                if drop
                    .iter()
                    .any(|name| self.layout.schemas.contains_key(name))
                {
                    return Err(Fault::unsupported("topology tables cannot be dropped"));
                }
                group = Some(1);
                batches
            }
        };
        if batches.len() > 1024 || batches.iter().map(|b| b.rows.len()).sum::<usize>() > MAX_ROWS {
            return Err(Fault::too_large());
        }

        for batch in batches {
            if batch.rows.is_empty() {
                return Err(Fault::invalid("empty batch"));
            }
            let t = if let Some(table) = self.layout.schemas.get(&batch.table) {
                table
            } else {
                if !checked.contains_key(&batch.table) {
                    checked.insert(batch.table.clone(), self.schema(&batch.table).await?);
                }
                &checked[&batch.table]
            };
            for row in &batch.rows {
                t.validate_row(row, batch.mode == Mode::Delete)?;
                t.key(row)?;
                let id = self.target(t, row)?;
                if group.replace(id).is_some_and(|g| g != id) {
                    return Err(Fault::unsupported(
                        "atomic writes must share a placement and shard",
                    ));
                }
            }
        }
        group.ok_or_else(|| Fault::invalid("empty transaction"))
    }
    pub async fn commit(&self, tx: Transaction) -> Result<Receipt> {
        let group = self.validate(&tx).await?;
        let bytes = tx.encode()?;
        drop(tx);
        self.group(group)?
            .write(vec![bytes])
            .await?
            .pop()
            .ok_or_else(Fault::internal)?
    }

    /// Commit independent operations in order with one quorum round. All
    /// targets are checked before proposing any part of the pipeline. The
    /// log frame is shared but each operation has its own outcome and cursor.
    pub async fn pipeline(&self, writes: Vec<Transaction>) -> Result<Vec<Result<Receipt>>> {
        if writes.is_empty() || writes.len() > state::MAX_PIPELINE {
            return Err(Fault::invalid("a pipeline requires 1 to 2048 writes"));
        }
        let mut group = None;
        let mut size = 0;
        let mut frames = Vec::with_capacity(writes.len());
        for tx in writes {
            if !matches!(tx.action, Action::Apply(_)) {
                return Err(Fault::unsupported("schema changes outside pipelines only"));
            }
            let id = self.validate(&tx).await?;
            if group.replace(id).is_some_and(|old| old != id) {
                return Err(Fault::unsupported(
                    "a pipeline must share one placement and shard",
                ));
            }
            let bytes = tx.encode()?;
            size += bytes.len();
            if size > crate::schema::MAX_COMMAND {
                return Err(Fault::too_large());
            }
            frames.push(bytes);
        }
        self.group(group.ok_or_else(Fault::internal)?)?
            .write(frames)
            .await
    }
    /// Use exact placement predicates to avoid requiring quorum on unrelated groups.
    pub fn route_filter(&self, t: &Table, filter: &Filter) -> Result<Vec<GroupId>> {
        let mut row = vec![None; t.columns.len()];
        for (i, value) in filter {
            let c = t
                .columns
                .get(*i)
                .ok_or_else(|| Fault::invalid("invalid filter column"))?;
            if let Some(v) = value {
                if c.kind.canonical(v)? != *v {
                    return Err(Fault::invalid("noncanonical filter"));
                }
                if row[*i].as_ref().is_some_and(|previous| previous != v) {
                    return Ok(vec![]);
                }
                row[*i] = Some(v.clone());
            } else if !c.nullable {
                return Ok(vec![]);
            }
        }
        if let Ok(group) = self.layout.route(&t.name, &row) {
            Ok(self
                .groups
                .contains_key(&group)
                .then_some(group)
                .into_iter()
                .collect())
        } else {
            Ok(self.hosted(&t.name))
        }
    }
    pub(crate) async fn lookup(
        &self,
        t: Arc<Table>,
        group: u64,
        keys: Vec<crate::schema::Key>,
    ) -> Result<Partition> {
        let layout = self.layout.clone();
        self.group(group)?
            .read(move |m| {
                if m.schema(&layout, &t.name)? != t {
                    return Err(Fault::conflict());
                }
                let rows = if let Some(current) = m.tables.get(&t.name) {
                    keys.into_iter()
                        .filter_map(|k| current.get(&k).cloned())
                        .collect()
                } else {
                    vec![]
                };
                Ok(Partition {
                    group,
                    revision: m.revision,
                    rows,
                })
            })
            .await
    }
    pub async fn select(
        &self,
        t: Arc<Table>,
        filter: Filter,
        limit: usize,
    ) -> Result<Vec<Partition>> {
        let ids = self.route_filter(&t, &filter)?;
        let layout = &self.layout;
        try_join_all(ids.into_iter().map(|id| {
            let (t, filter, layout) = (t.clone(), filter.clone(), layout.clone());
            self.groups[&id].read(move |m| {
                if m.schema(&layout, &t.name)? != t {
                    return Err(Fault::conflict());
                }
                Ok(Partition {
                    group: id,
                    revision: m.revision,
                    rows: filtered(m, &t, &filter, limit)?,
                })
            })
        }))
        .await
    }
    pub async fn subscribe(
        &self,
        t: Arc<Table>,
        since: Option<Cursor>,
        initial: bool,
    ) -> Result<Vec<FeedPart>> {
        self.subscribe_where(t, since, initial, vec![]).await
    }

    /// Match immutable key columns so each update or tombstone can be routed
    /// from its new data alone. A mutable predicate would require both images.
    pub async fn subscribe_where(
        &self,
        t: Arc<Table>,
        since: Option<Cursor>,
        initial: bool,
        filter: Filter,
    ) -> Result<Vec<FeedPart>> {
        for (index, value) in &filter {
            if value.is_none()
                || t.columns
                    .get(*index)
                    .is_none_or(|column| !t.primary_key.contains(&column.name))
            {
                return Err(Fault::invalid(
                    "subscription filters require non-null primary key fields",
                ));
            }
        }
        let ids = self.route_filter(&t, &filter)?;
        if ids.is_empty() {
            return Err(Fault::forbidden());
        }
        if let Some(cursor) = &since
            && (initial || cursor.len() != ids.len() || ids.iter().any(|k| !cursor.contains_key(k)))
        {
            return Err(Fault::invalid(
                "cursor does not describe the local placement set",
            ));
        }
        try_join_all(ids.into_iter().map(|id| {
            let (t, layout) = (t.clone(), self.layout.clone());
            let filter = filter.clone();
            let since = since.as_ref().map(|c| c[&id]);
            let h = &self.groups[&id];
            let events = h.events.clone();
            h.read(move |m| {
                if m.schema(&layout, &t.name)? != t {
                    return Err(Fault::conflict());
                }
                if since.is_some_and(|i| i < m.lost_before || i > m.revision) {
                    return Err(Fault::new(
                        "72000",
                        "change cursor expired, request a fresh snapshot",
                    ));
                }
                // This registration and the snapshot run in one turn on the owner.
                let incoming = events.subscribe();
                let history = if let Some(s) = since {
                    m.history
                        .iter()
                        .filter(|e| {
                            e.receipt.index > s && e.changes.iter().any(|c| c.table == t.name)
                        })
                        .cloned()
                        .collect()
                } else {
                    vec![]
                };
                let initial = if initial {
                    filtered(m, &t, &filter, usize::MAX)?
                } else {
                    vec![]
                };
                Ok(FeedPart {
                    group: id,
                    revision: m.revision,
                    history,
                    initial,
                    incoming,
                })
            })
        }))
        .await
    }
}
