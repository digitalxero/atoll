//! The deterministic state machine. Only committed entries reach this module.
//! Preflight the entire transaction before changing a single row.
use crate::{
    config::{GroupId, Layout},
    error::{Fault, Result},
    schema::{Key, MAX_COMMAND, MAX_ROWS, Row, Table},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::Arc,
};
use uuid::Uuid;

pub const MAX_PIPELINE: usize = 2048;
pub const MAX_RECEIPTS: usize = 65_536;
// Leave headroom for the schema, receipts and replay window. Exceeding
// checkpoint capacity must reject a write before modifying replicated data.
pub const MAX_DATA_BYTES: usize = 640 * 1024 * 1024;
const MAX_SCHEMA_BYTES: usize = 8 * 1024 * 1024;
const MAX_HISTORY: usize = 4096;
const HISTORY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Insert,
    Upsert,
    Update,
    Delete,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Batch {
    pub table: String,
    pub mode: Mode,
    pub rows: Vec<Arc<Row>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Action {
    Apply(Vec<Batch>),
    Schema {
        create: Vec<Table>,
        drop: Vec<String>,
        batches: Vec<Batch>,
    },
    /// A plain SQL insert into a table created with DDL. The key must be
    /// absent and the definition must still match the bound statement.
    InsertIfSchema {
        schema: Arc<Table>,
        batch: Batch,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Transaction {
    pub id: Uuid,
    pub expect: Option<u64>,
    pub action: Action,
}
impl Transaction {
    pub fn write(batches: Vec<Batch>) -> Self {
        Self {
            id: Uuid::new_v4(),
            expect: None,
            action: Action::Apply(batches),
        }
    }
    pub fn encode(&self) -> Result<Vec<u8>> {
        let content = postcard::to_stdvec(self).map_err(|_| Fault::internal())?;
        if content.len() > MAX_COMMAND {
            return Err(Fault::too_large());
        }
        Ok(content)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Receipt {
    pub id: Uuid,
    pub group: GroupId,
    pub index: u64,
    pub affected: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub receipt: Receipt,
    pub changes: Vec<Batch>,
    pub bytes: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Cached {
    hash: [u8; 32],
    result: Result<Receipt>,
}
type Rows = HashMap<Key, Arc<Row>>;
// Upper bound on the serialized key/value, including length prefixes and
// option discriminants. This must stay deterministic on every architecture.
fn row_cost(key: &Key, row: &Row) -> usize {
    key.len()
        + 16
        + row
            .iter()
            .map(|v| v.as_ref().map_or(1, |s| s.len() + 6))
            .sum::<usize>()
}
// Both paths use the same conflict and space accounting. A missing
// UPDATE or DELETE succeeds with zero affected rows.
fn proposed_bytes(
    mode: Mode,
    bytes: usize,
    key: &Key,
    row: &Row,
    previous: Option<&Arc<Row>>,
) -> Result<Option<usize>> {
    let retained = match (mode, previous) {
        (Mode::Insert, Some(_)) => return Err(Fault::new("23505", "duplicate primary key")),
        (Mode::Update | Mode::Delete, None) => return Ok(None),
        (_, Some(old)) => bytes - row_cost(key, old),
        _ => bytes,
    };
    Ok(Some(if mode == Mode::Delete {
        retained
    } else {
        retained + row_cost(key, row)
    }))
}
fn capacity(bytes: usize) -> Result<()> {
    if bytes > MAX_DATA_BYTES {
        Err(Fault::new("53100", "replica data limit reached"))
    } else {
        Ok(())
    }
}
fn table_cost(rows: &Rows) -> usize {
    rows.iter().map(|(key, row)| row_cost(key, row)).sum()
}
fn check_catalog(tables: &BTreeMap<String, Arc<Table>>) -> Result<()> {
    if tables.len() > 4096
        || postcard::to_stdvec(tables)
            .map_err(|_| Fault::internal())?
            .len()
            > MAX_SCHEMA_BYTES
    {
        return Err(Fault::too_large());
    }
    Ok(())
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Machine {
    pub revision: u64,
    pub data_bytes: usize,
    pub rows_written: u64,
    pub tx_count: u64,
    pub dynamic: BTreeMap<String, Arc<Table>>,
    pub tables: BTreeMap<String, Rows>,
    receipts: HashMap<Uuid, Cached>,
    order: VecDeque<Uuid>,
    pub history: VecDeque<Arc<Event>>,
    history_bytes: usize,
    pub lost_before: u64,
}
#[derive(Debug)]
pub struct Applied {
    pub receipt: Result<Receipt>,
    pub event: Option<Arc<Event>>,
}
impl Machine {
    pub(super) fn backup_data(&self) -> Self {
        Self {
            revision: self.revision,
            data_bytes: self.data_bytes,
            dynamic: self.dynamic.clone(),
            tables: self.tables.clone(),
            ..Self::default()
        }
    }
    pub fn schema(&self, layout: &Layout, name: &str) -> Result<Arc<Table>> {
        layout
            .schemas
            .get(name)
            .or_else(|| self.dynamic.get(name))
            .cloned()
            .ok_or_else(Fault::unknown_table)
    }
    /// On-demand accounting for SQL metadata. Reuse the capacity calculation
    /// and separate the primary-key map from its stored rows.
    pub(super) fn relation_sizes(&self) -> BTreeMap<String, (u64, u64)> {
        self.tables
            .iter()
            .map(|(name, rows)| {
                let mut data = 0;
                let mut index = 0;
                for (key, row) in rows {
                    data += (row_cost(key, row) - key.len()) as u64;
                    index += key.len() as u64;
                }
                (name.clone(), (data, index))
            })
            .collect()
    }

    pub fn count(&self) -> usize {
        self.tables.values().map(HashMap::len).sum()
    }
    pub fn apply(
        &mut self,
        layout: &Layout,
        group: u64,
        index: u64,
        tx: Transaction,
        hash: [u8; 32],
        bytes: usize,
    ) -> Applied {
        let id = tx.id;
        if let Some(stored) = self.receipts.get(&id) {
            let receipt = if stored.hash == hash {
                stored.result.clone()
            } else {
                Err(Fault::new(
                    "23505",
                    "request ID already used for different content",
                ))
            };
            return Applied {
                receipt,
                event: None,
            };
        }
        let mut changes = vec![];
        let receipt = if tx.expect.is_some_and(|x| x != self.revision) {
            Err(Fault::conflict())
        } else {
            self.execute(layout, group, index, tx.action, &mut changes)
                .map(|affected| Receipt {
                    id,
                    group,
                    index,
                    affected,
                })
        };
        let mut event = None;
        if let Ok(r) = &receipt {
            self.revision = index;
            self.tx_count += 1;
            self.rows_written += r.affected;
            if !changes.is_empty() {
                let delta = Arc::new(Event {
                    receipt: r.clone(),
                    changes,
                    bytes,
                });
                self.history_bytes += bytes;
                self.history.push_back(delta.clone());
                event = Some(delta);
                while self.history.len() > MAX_HISTORY || self.history_bytes > HISTORY_BYTES {
                    if let Some(old) = self.history.pop_front() {
                        self.lost_before = old.receipt.index;
                        self.history_bytes -= old.bytes;
                    }
                }
            }
        }
        self.receipts.insert(
            id,
            Cached {
                hash,
                result: receipt.clone(),
            },
        );
        self.order.push_back(id);
        if self.order.len() > MAX_RECEIPTS
            && let Some(old) = self.order.pop_front()
        {
            self.receipts.remove(&old);
        }
        Applied { receipt, event }
    }
    fn execute(
        &mut self,
        layout: &Layout,
        group: u64,
        _index: u64,
        action: Action,
        changes: &mut Vec<Batch>,
    ) -> Result<u64> {
        match action {
            Action::InsertIfSchema { schema, batch } => {
                if group != 1
                    || batch.mode != Mode::Insert
                    || self.dynamic.get(&batch.table) != Some(&schema)
                {
                    return Err(Fault::conflict());
                }
                self.execute(layout, group, _index, Action::Apply(vec![batch]), changes)
            }
            Action::Schema {
                create,
                drop,
                batches,
            } => {
                if group != 1 || create.len() + drop.len() > 256 {
                    return Err(Fault::invalid("invalid schema transaction"));
                }
                let mut next = self.dynamic.clone();
                for schema in create {
                    schema.validate()?;
                    if schema.shards != 1
                        || schema.shard_by.is_some()
                        || !schema.exclude.is_empty()
                        || layout.schemas.contains_key(&schema.name)
                        || next.contains_key(&schema.name)
                    {
                        return Err(Fault::new("42P07", "invalid or duplicate table"));
                    }
                    next.insert(schema.name.clone(), Arc::new(schema));
                }
                for table in &drop {
                    if next.remove(table).is_none()
                        || !self.dynamic.contains_key(table)
                        || batches.iter().any(|b| &b.table == table)
                    {
                        return Err(Fault::invalid("invalid table drop"));
                    }
                }
                check_catalog(&next)?;
                let old = std::mem::replace(&mut self.dynamic, next);
                let result = if batches.is_empty() {
                    Ok(0)
                } else {
                    self.execute(layout, group, _index, Action::Apply(batches), changes)
                };
                if result.is_err() {
                    self.dynamic = old;
                    return result;
                }
                if !drop.is_empty() {
                    for name in drop {
                        if let Some(rows) = self.tables.remove(&name) {
                            self.data_bytes -= table_cost(&rows);
                        }
                    }
                    self.lost_before = _index;
                    self.history.clear();
                    self.history_bytes = 0;
                }
                result
            }
            Action::Apply(mut batches) if batches.len() == 1 && batches[0].rows.len() == 1 => {
                // A single row has no dependent mutations. Validate it completely
                // before changing the table, without building a staging map.
                let batch = batches.pop().expect("single batch");
                let row = &batch.rows[0];
                let table = self.schema(layout, &batch.table)?;
                table.validate_row(row, batch.mode == Mode::Delete)?;
                if layout.route(&batch.table, row)? != group {
                    return Err(Fault::forbidden());
                }
                let key = table.key(row)?;
                let previous = self
                    .tables
                    .get(&batch.table)
                    .and_then(|rows| rows.get(&key));
                let Some(bytes) = proposed_bytes(batch.mode, self.data_bytes, &key, row, previous)?
                else {
                    return Ok(0);
                };
                capacity(bytes)?;
                let rows = match self.tables.get_mut(&batch.table) {
                    Some(rows) => rows,
                    None => self.tables.entry(batch.table.clone()).or_default(),
                };
                if batch.mode == Mode::Delete {
                    rows.remove(&key);
                } else {
                    rows.insert(key, row.clone());
                }
                self.data_bytes = bytes;
                changes.push(batch);
                Ok(1)
            }
            Action::Apply(batches) => {
                let count = batches.iter().map(|b| b.rows.len()).sum::<usize>();
                if count == 0 || count > MAX_ROWS || batches.len() > 1024 {
                    return Err(Fault::invalid("invalid transaction size"));
                }
                let mut pending: BTreeMap<String, HashMap<Key, Option<Arc<Row>>>> = BTreeMap::new();
                let mut affected = 0;
                let mut bytes = self.data_bytes;
                for batch in batches {
                    let table = self.schema(layout, &batch.table)?;
                    let old = self.tables.get(&batch.table);
                    let staged = pending
                        .entry(batch.table.clone())
                        .or_insert_with(|| HashMap::with_capacity(batch.rows.len()));
                    let mut rows = Vec::with_capacity(batch.rows.len());
                    for row in batch.rows {
                        table.validate_row(&row, batch.mode == Mode::Delete)?;
                        if layout.route(&table.name, &row)? != group {
                            return Err(Fault::forbidden());
                        }
                        let key = table.key(&row)?;
                        let previous = match staged.get(&key) {
                            Some(row) => row.as_ref(),
                            None => old.and_then(|o| o.get(&key)),
                        };
                        let Some(next) = proposed_bytes(batch.mode, bytes, &key, &row, previous)?
                        else {
                            continue;
                        };
                        bytes = next;
                        staged.insert(key, (batch.mode != Mode::Delete).then(|| row.clone()));
                        rows.push(row);
                        affected += 1;
                    }
                    if !rows.is_empty() {
                        changes.push(Batch { rows, ..batch });
                    }
                }
                capacity(bytes)?;
                self.data_bytes = bytes;
                for (table, mutations) in pending {
                    let target = self.tables.entry(table).or_default();
                    for (key, row) in mutations {
                        if let Some(row) = row {
                            target.insert(key, row);
                        } else {
                            target.remove(&key);
                        }
                    }
                }
                Ok(affected)
            }
        }
    }
    pub fn validate_image(&self, layout: &Layout, group: GroupId) -> Result<()> {
        check_catalog(&self.dynamic)?;
        if self.data_bytes != self.tables.values().map(table_cost).sum::<usize>()
            || self.data_bytes > MAX_DATA_BYTES
            || self.history_bytes > HISTORY_BYTES
            || self
                .history
                .iter()
                .any(|event| event.receipt.group != group || event.receipt.index > self.revision)
            || self.lost_before > self.revision
            || self.order.len() != self.receipts.len()
            || self.order.len() > MAX_RECEIPTS
            || self.history.len() > MAX_HISTORY
            || self.history_bytes != self.history.iter().map(|e| e.bytes).sum::<usize>()
        {
            return Err(Fault::invalid("snapshot accounting mismatch"));
        }
        for (name, t) in &self.dynamic {
            if group != 1
                || layout.schemas.contains_key(name)
                || &t.name != name
                || !t.exclude.is_empty()
                || t.shards != 1
            {
                return Err(Fault::invalid("snapshot schema mismatch"));
            }
            t.validate()?;
        }
        for (name, rows) in &self.tables {
            let t = self.schema(layout, name)?;
            for (key, row) in rows {
                t.validate_row(row, false)?;
                if t.key(row)? != *key || layout.route(name, row)? != group {
                    return Err(Fault::invalid("snapshot key or group mismatch"));
                }
            }
        }
        for event in &self.history {
            for batch in &event.changes {
                let t = self.schema(layout, &batch.table)?;
                for row in &batch.rows {
                    t.validate_row(row, batch.mode == Mode::Delete)?;
                    if layout.route(&t.name, row)? != group {
                        return Err(Fault::invalid("misplaced history"));
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Topology;
    use sha2::{Digest, Sha256};

    #[test]
    fn insert_rechecks_bound_schema_when_the_raft_entry_applies() {
        let layout = Layout::build(&Topology::local(1, 7432).unwrap()).unwrap();
        let mut schema = (*layout.schemas["orders"]).clone();
        schema.name = "shipments".into();
        schema.exclude.clear();
        let row = schema
            .json_row(
                &serde_json::json!({"customer_id":"blue","id":1,"status":"sent"}),
                false,
            )
            .unwrap();
        let mut replacement = schema.clone();
        let index = replacement.index("status").unwrap();
        replacement.columns[index].name = "recipient".into();
        replacement.validate().unwrap();
        let mut machine = Machine::default();
        let batch = Batch {
            table: schema.name.clone(),
            mode: Mode::Insert,
            rows: vec![Arc::new(row)],
        };
        let schema = Arc::new(schema);
        let action = Action::InsertIfSchema {
            schema: schema.clone(),
            batch,
        };
        let encoded = postcard::to_stdvec(&action).unwrap();
        let mut changes = vec![];
        machine
            .dynamic
            .insert(schema.name.clone(), Arc::new(replacement));
        let replay = postcard::from_bytes(&encoded).unwrap();
        let error = machine
            .execute(&layout, 1, 5, replay, &mut changes)
            .unwrap_err();
        assert_eq!(error.code, "40001");
        assert!(changes.is_empty() && machine.tables.is_empty());
        machine.dynamic.insert(schema.name.clone(), schema);
        assert_eq!(machine.execute(&layout, 1, 6, action, &mut changes), Ok(1));
        assert_eq!(machine.count(), 1);
        assert_eq!(changes.len(), 1);
    }

    #[test]
    fn single_row_path_matches_staged_mutations() {
        let layout = Layout::build(&Topology::local(3, 7432).unwrap()).unwrap();
        let mut direct = Machine::default();
        let mut staged = Machine::default();
        for (i, mode) in [
            Mode::Update,
            Mode::Delete,
            Mode::Insert,
            Mode::Insert,
            Mode::Upsert,
            Mode::Update,
            Mode::Delete,
            Mode::Delete,
            Mode::Upsert,
        ]
        .into_iter()
        .enumerate()
        {
            let mut input = serde_json::json!({"customer_id":"y","id":1});
            if mode != Mode::Delete {
                input["status"] = serde_json::json!("x".repeat(i * 23));
            }
            let batch = Batch {
                table: "orders".into(),
                mode,
                rows: vec![Arc::new(
                    layout.schemas["orders"]
                        .json_row(&input, mode == Mode::Delete)
                        .unwrap(),
                )],
            };
            let no_op = Batch {
                table: "orders".into(),
                mode: Mode::Delete,
                rows: vec![Arc::new(
                    layout.schemas["orders"]
                        .json_row(&serde_json::json!({"customer_id":"z","id":2}), true)
                        .unwrap(),
                )],
            };
            let mut a = vec![];
            let mut b = vec![];
            let left = direct.execute(
                &layout,
                1,
                i as u64,
                Action::Apply(vec![batch.clone()]),
                &mut a,
            );
            let right = staged.execute(
                &layout,
                1,
                i as u64,
                Action::Apply(vec![batch, no_op]),
                &mut b,
            );
            assert_eq!(left, right);
            assert_eq!(direct.data_bytes, staged.data_bytes);
            assert_eq!(direct.count(), staged.count());
            assert_eq!(
                postcard::to_stdvec(&a).unwrap(),
                postcard::to_stdvec(&b).unwrap()
            );
            if direct.count() > 0 {
                assert_eq!(direct.tables, staged.tables);
            }
            direct.validate_image(&layout, 1).unwrap();
        }
    }
    #[test]
    fn oversized_change_never_commits_a_partial_table() {
        let layout = Layout::build(&Topology::local(1, 7432).unwrap()).unwrap();
        let row = Arc::new(
            layout.schemas["orders"]
                .json_row(&serde_json::json!({"customer_id":"a","id":1}), false)
                .unwrap(),
        );
        let tx = Transaction::write(vec![Batch {
            table: "orders".into(),
            mode: Mode::Insert,
            rows: vec![row],
        }]);
        let mut m = Machine {
            data_bytes: MAX_DATA_BYTES - 1,
            ..Machine::default()
        };
        let result = m.apply(&layout, 1, 1, tx, [0; 32], 80);
        assert_eq!(result.receipt.unwrap_err().code, "53100");
        assert_eq!(m.count(), 0);
        assert_eq!(m.data_bytes, MAX_DATA_BYTES - 1);
        assert!(m.history.is_empty());
    }
    #[test]
    fn all_or_nothing_and_retries_survive_snapshot() {
        let plan = Layout::build(&Topology::local(3, 9000).unwrap()).unwrap();
        let mut m = Machine::default();
        let row = Arc::new(
            plan.schemas["orders"]
                .json_row(&serde_json::json!({"id":1,"customer_id":"x"}), false)
                .unwrap(),
        );
        let id = plan.route("orders", &row).unwrap();
        let mut tx = Transaction::write(vec![Batch {
            table: "orders".into(),
            mode: Mode::Insert,
            rows: vec![row.clone(), row.clone()],
        }]);
        let apply = |m: &mut Machine, tx: Transaction, index, group| {
            let b = tx.encode().unwrap();
            m.apply(&plan, group, index, tx, Sha256::digest(&b).into(), b.len())
        };
        assert_eq!(
            apply(&mut m, tx.clone(), 1, id).receipt.unwrap_err().code,
            "23505"
        );
        assert_eq!(m.count(), 0);
        tx.id = Uuid::new_v4();
        if let Action::Apply(bs) = &mut tx.action {
            bs[0].rows.pop();
        }
        let ok = apply(&mut m, tx.clone(), 2, id);
        assert!(ok.event.is_some());
        let mut copy: Machine = postcard::from_bytes(&postcard::to_stdvec(&m).unwrap()).unwrap();
        copy.validate_image(&plan, id).unwrap();
        assert!(copy.validate_image(&plan, 1).is_err());
        let retried = apply(&mut copy, tx.clone(), 3, id);
        assert!(retried.event.is_none());
        assert_eq!(retried.receipt, ok.receipt);
        tx.expect = Some(0);
        assert_eq!(
            apply(&mut copy, tx.clone(), 4, id)
                .receipt
                .unwrap_err()
                .code,
            "23505"
        );
        tx.id = Uuid::new_v4();
        assert_eq!(
            apply(&mut copy, tx, 5, id).receipt.unwrap_err().code,
            "40001"
        );
        assert_eq!(copy.revision, 2);
    }
}
