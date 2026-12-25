//! Durable, single-owner Raft storage. The hard state, log suffix and checkpoint
//! are changed in one synchronous redb transaction before sending acknowledgements.
use super::state::Machine;
use crate::config::{Group, Layout, Node, write_private};
use anyhow::{Context, Result, ensure};
use protobuf::Message as _;
use raft::{
    GetEntriesContext, RaftState, Storage, StorageError,
    eraftpb::{ConfState, Entry, EntryType, HardState, Snapshot},
};
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, fs};

const META: TableDefinition<&str, &[u8]> = TableDefinition::new("metadata");
const LOG: TableDefinition<u64, &[u8]> = TableDefinition::new("entries");
pub const MAX_SNAPSHOT: usize = 768 * 1024 * 1024;

pub struct Store {
    db: Database,
    state: RaftState,
    checkpoint: Snapshot,
    log: VecDeque<Entry>,
    scope: [u8; 32],
    pub bytes: u64,
}
fn seal(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 32);
    out.extend_from_slice(&Sha256::digest(data));
    out.extend_from_slice(data);
    out
}
fn unseal(data: &[u8]) -> Result<&[u8]> {
    ensure!(
        data.len() >= 32 && Sha256::digest(&data[32..])[..] == data[..32],
        "record checksum mismatch"
    );
    Ok(&data[32..])
}
fn size(entry: &Entry) -> u64 {
    u64::from(entry.compute_size())
}
fn check_entry(entry: &Entry, expected: u64) -> Result<()> {
    ensure!(
        entry.index == expected
            && entry.term > 0
            && entry.get_entry_type() == EntryType::EntryNormal,
        "unexpected log entry at {expected}"
    );
    Ok(())
}

pub fn open_all(node: &Node, layout: &Layout) -> Result<Vec<(Group, Store, Machine)>> {
    let bootstrap = node.home.join("bootstrap");
    let active = node.home.join("initialized");
    let new = bootstrap.try_exists()?;
    ensure!(
        new != active.try_exists()?,
        "node must have exactly one bootstrap or initialization record"
    );
    let marker = if new { &bootstrap } else { &active };
    let identity = hex::encode(node.fingerprint());
    ensure!(
        fs::read_to_string(marker)? == identity,
        "cluster fingerprint changed, refusing to start"
    );
    let mut out = vec![];
    for group in layout
        .groups
        .values()
        .filter(|g| g.voters.contains(&node.node))
    {
        let mut store =
            Store::open(node, group, new).with_context(|| format!("open replica {}", group.id))?;
        if new && !node.restore.is_empty() && store.index() == 0 {
            ensure!(
                store.commit() == 0 && store.last_index()? == 0,
                "restore requires a new replica"
            );
            let image = super::backup::load(node, layout, group.id)?;
            let snap = store.encode(1, 1, &image)?;
            let hs = HardState {
                term: 1,
                commit: 1,
                ..Default::default()
            };
            store.persist(Some(&hs), &[], &snap)?;
        }
        let image = store.decode(&store.checkpoint, layout, group.id)?;
        out.push((group.clone(), store, image));
    }
    // The server must not listen until every file and this transition are durable.
    if new {
        fs::File::open(&node.home)?.sync_all()?;
        fs::rename(&bootstrap, &active)?;
        fs::File::open(&node.home)?.sync_all()?;
    }
    Ok(out)
}
impl Store {
    fn open(node: &Node, group: &Group, creating: bool) -> Result<Self> {
        let path = node.home.join(format!("group-{}.redb", group.id));
        let fresh = !path.try_exists()?;
        ensure!(
            creating || !fresh,
            "missing durable state for an initialized replica"
        );
        let scope: [u8; 32] = Sha256::new()
            .chain_update(node.fingerprint())
            .chain_update(group.id.to_be_bytes())
            .finalize()
            .into();
        let identity = Sha256::new()
            .chain_update(scope)
            .chain_update(node.node.to_be_bytes())
            .finalize();
        let mut builder = Database::builder();
        builder.set_cache_size(8 * 1024 * 1024);
        let db = if fresh {
            write_private(&path, [])?;
            let db = builder.create(&path)?;
            let w = db.begin_write()?;
            {
                let mut table = w.open_table(META)?;
                table.insert("identity", &identity[..])?;
                table.insert("hard", seal(&[]).as_slice())?;
                w.open_table(LOG)?;
            }
            w.commit()?;
            db
        } else {
            builder.open(&path)?
        };
        let r = db.begin_read()?;
        let table = r.open_table(META)?;
        ensure!(
            table
                .get("identity")?
                .context("missing replica identity")?
                .value()
                == &identity[..],
            "wrong cluster, replica, or group"
        );
        let hard_state = HardState::parse_from_bytes(unseal(
            table.get("hard")?.context("missing hard state")?.value(),
        )?)?;
        let mut conf_state = ConfState::default();
        conf_state.set_voters(group.voters.clone());
        let state = RaftState {
            hard_state,
            conf_state,
        };
        let checkpoint = if let Some(data) = table.get("snapshot")? {
            Snapshot::parse_from_bytes(unseal(data.value())?)?
        } else {
            Snapshot::default()
        };
        let mut index = checkpoint.get_metadata().index;
        let mut term = checkpoint.get_metadata().term;
        ensure!(index <= state.hard_state.commit, "uncommitted checkpoint");
        let mut log = VecDeque::new();
        let mut bytes = 0;
        for item in r.open_table(LOG)?.iter()? {
            let (key, record) = item?;
            let entry = Entry::parse_from_bytes(unseal(record.value())?)?;
            index += 1;
            check_entry(&entry, index)?;
            ensure!(
                key.value() == index && entry.term >= term,
                "log sequence mismatch"
            );
            term = entry.term;
            bytes += size(&entry);
            log.push_back(entry);
        }
        ensure!(
            index >= state.hard_state.commit && term <= state.hard_state.term,
            "hard state inconsistent with durable log"
        );
        Ok(Self {
            db,
            state,
            log,
            checkpoint,
            bytes,
            scope,
        })
    }
    pub fn index(&self) -> u64 {
        self.checkpoint.get_metadata().index
    }
    pub fn commit(&self) -> u64 {
        self.state.hard_state.commit
    }
    pub fn decode(&self, snap: &Snapshot, layout: &Layout, group: u64) -> Result<Machine> {
        let meta = snap.get_metadata();
        if meta.index == 0 {
            ensure!(snap.data.is_empty(), "invalid genesis");
            return Ok(Machine::default());
        }
        ensure!(
            meta.term != 0 && meta.get_conf_state() == &self.state.conf_state,
            "checkpoint has different voters"
        );
        let bytes = unseal(&snap.data)?;
        ensure!(
            bytes.len() >= 48
                && bytes[..32] == self.scope
                && bytes[32..40] == meta.index.to_be_bytes()
                && bytes[40..48] == meta.term.to_be_bytes(),
            "checkpoint does not match replica"
        );
        let (image, rest): (Machine, &[u8]) = postcard::take_from_bytes(&bytes[48..])?;
        ensure!(
            rest.is_empty()
                && image.revision <= meta.index.saturating_mul(super::state::MAX_PIPELINE as u64),
            "invalid checkpoint boundary"
        );
        image.validate_image(layout, group)?;
        Ok(image)
    }

    pub fn persist(
        &mut self,
        hs: Option<&HardState>,
        entries: &[Entry],
        snapshot: &Snapshot,
    ) -> Result<()> {
        let replace = snapshot.get_metadata().index > 0;
        if hs.is_none() && entries.is_empty() && !replace {
            return Ok(());
        }
        let old = &self.state.hard_state;
        let next = hs.unwrap_or(old);
        ensure!(
            next.term >= old.term && next.commit >= old.commit,
            "hard state regression"
        );
        let mut end = self.last_index()?;
        if replace {
            end = snapshot.get_metadata().index;
            ensure!(
                end >= old.commit
                    && end > self.index()
                    && snapshot.get_metadata().get_conf_state() == &self.state.conf_state,
                "stale or mismatched snapshot"
            );
        }
        let mut keep = if replace { 0 } else { self.log.len() };
        if let Some(first) = entries.first() {
            let base = if replace { end } else { self.index() };
            ensure!(
                first.index > old.commit && first.index > base && first.index <= end + 1,
                "invalid Raft suffix replacement"
            );
            keep = (first.index - base - 1) as usize;
            for (i, e) in entries.iter().enumerate() {
                check_entry(e, first.index + i as u64)?;
            }
            end = first.index + entries.len() as u64 - 1;
        }
        ensure!(
            next.commit <= end && (!replace || next.commit >= snapshot.get_metadata().index),
            "commit outside log"
        );
        let w = self.db.begin_write()?;
        {
            let mut meta = w.open_table(META)?;
            if let Some(h) = hs {
                meta.insert("hard", seal(&h.write_to_bytes()?).as_slice())?;
            }
            if replace {
                meta.insert("snapshot", seal(&snapshot.write_to_bytes()?).as_slice())?;
            }
            if replace || !entries.is_empty() {
                let mut log = w.open_table(LOG)?;
                if replace {
                    log.retain(|_, _| false)?;
                } else if keep < self.log.len() {
                    log.retain_in(entries[0].index.., |_, _| false)?;
                }
                for e in entries {
                    log.insert(e.index, seal(&e.write_to_bytes()?).as_slice())?;
                }
            }
        }
        w.commit()?;
        if let Some(h) = hs {
            self.state.hard_state = h.clone();
        }
        if replace {
            self.checkpoint = snapshot.clone();
        }
        while self.log.len() > keep {
            self.bytes -= size(&self.log.pop_back().unwrap());
        }
        for e in entries {
            self.bytes += size(e);
            self.log.push_back(e.clone());
        }
        Ok(())
    }
    pub fn mark_committed(&mut self, index: u64) -> Result<()> {
        let mut hs = self.state.hard_state.clone();
        hs.commit = index;
        self.persist(Some(&hs), &[], &Snapshot::default())
    }
    fn encode(&self, index: u64, term: u64, image: &Machine) -> Result<Snapshot> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&self.scope);
        buf.extend_from_slice(&index.to_be_bytes());
        buf.extend_from_slice(&term.to_be_bytes());
        let buf = postcard::to_io(image, buf)?;
        ensure!(
            buf.len() <= MAX_SNAPSHOT,
            "checkpoint exceeds preview storage limit"
        );
        let mut snap = Snapshot::default();
        snap.mut_metadata().index = index;
        snap.mut_metadata().term = term;
        snap.mut_metadata()
            .set_conf_state(self.state.conf_state.clone());
        snap.data = seal(&buf).into();
        drop(buf);
        Ok(snap)
    }
    pub fn compact(&mut self, index: u64, image: &Machine) -> Result<u64> {
        if index <= self.index() {
            return Ok(self.index());
        }
        ensure!(
            index <= self.commit()
                && image.revision <= index.saturating_mul(super::state::MAX_PIPELINE as u64),
            "attempt to checkpoint uncommitted state"
        );
        let term = self.term(index)?;
        let snap = self.encode(index, term, image)?;
        let w = self.db.begin_write()?;
        w.open_table(META)?
            .insert("snapshot", seal(&snap.write_to_bytes()?).as_slice())?;
        w.open_table(LOG)?.retain_in(..=index, |_, _| false)?;
        w.commit()?;
        while self.log.front().is_some_and(|x| x.index <= index) {
            self.bytes -= size(&self.log.pop_front().unwrap())
        }
        self.checkpoint = snap;
        Ok(index)
    }
}
impl Storage for Store {
    fn initial_state(&self) -> raft::Result<RaftState> {
        Ok(self.state.clone())
    }
    fn first_index(&self) -> raft::Result<u64> {
        Ok(self.index() + 1)
    }
    fn last_index(&self) -> raft::Result<u64> {
        Ok(self.index() + self.log.len() as u64)
    }
    fn term(&self, index: u64) -> raft::Result<u64> {
        if index == self.index() {
            return Ok(self.checkpoint.get_metadata().term);
        }
        if index < self.index() {
            return Err(StorageError::Compacted.into());
        }
        self.log
            .get((index - self.index() - 1) as usize)
            .map(|x| x.term)
            .ok_or_else(|| StorageError::Unavailable.into())
    }
    fn entries(
        &self,
        low: u64,
        high: u64,
        max_size: impl Into<Option<u64>>,
        _context: GetEntriesContext,
    ) -> raft::Result<Vec<Entry>> {
        let first = self.first_index()?;
        if low < first {
            return Err(StorageError::Compacted.into());
        }
        if high > self.last_index()? + 1 || high < low {
            return Err(StorageError::Unavailable.into());
        }
        let mut entries = Vec::new();
        let mut bytes = 0;
        let max = max_size.into().unwrap_or(u64::MAX);
        for e in self
            .log
            .range((low - first) as usize..(high - first) as usize)
        {
            bytes += size(e);
            if !entries.is_empty() && bytes > max {
                break;
            }
            entries.push(e.clone());
        }
        Ok(entries)
    }
    fn snapshot(&self, index: u64, to: u64) -> raft::Result<Snapshot> {
        if self.index() == 0 || index > self.index() || !self.state.conf_state.voters.contains(&to)
        {
            return Err(StorageError::SnapshotTemporarilyUnavailable.into());
        }
        Ok(self.checkpoint.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Topology, provision};
    fn entry(index: u64, term: u64) -> Entry {
        Entry {
            index,
            term,
            ..Default::default()
        }
    }
    fn hard(term: u64, commit: u64) -> HardState {
        HardState {
            term,
            commit,
            ..Default::default()
        }
    }
    fn setup() -> (tempfile::TempDir, Node, Layout) {
        let dir = tempfile::tempdir().unwrap();
        let top = Topology::local(1, 7432).unwrap();
        let layout = Layout::build(&top).unwrap();
        provision(dir.path(), top, "127.0.0.1".parse().unwrap()).unwrap();
        let node = Node::load(&dir.path().join("node-1")).unwrap();
        (dir, node, layout)
    }
    #[test]
    fn replace_uncommitted_tail_and_preserve_checkpoint_across_reopen() {
        let (_dir, node, layout) = setup();
        let (_, mut s, _) = open_all(&node, &layout).unwrap().pop().unwrap();
        let empty = Snapshot::default();
        s.persist(
            Some(&hard(1, 1)),
            &[entry(1, 1), entry(2, 1), entry(3, 1)],
            &empty,
        )
        .unwrap();
        assert!(
            s.persist(Some(&hard(2, 1)), &[entry(1, 2)], &empty)
                .is_err()
        );
        s.persist(Some(&hard(2, 2)), &[entry(2, 2)], &empty)
            .unwrap();
        assert_eq!(s.last_index().unwrap(), 2);
        assert!(s.mark_committed(3).is_err());
        s.compact(1, &Machine::default()).unwrap();
        assert!(s.snapshot(1, 2).is_err());
        assert!(s.snapshot(2, 1).is_err());
        assert_eq!(s.snapshot(1, 1).unwrap().get_metadata().term, 1);
        assert!(open_all(&node, &layout).is_err());
        drop(s);
        let (_, s, image) = open_all(&node, &layout).unwrap().pop().unwrap();
        assert_eq!(image.revision, 0);
        assert_eq!(s.index(), 1);
        assert_eq!(s.commit(), 2);
        assert!(s.term(0).is_err());
        assert_eq!(s.term(1).unwrap(), 1);
        assert_eq!(s.term(2).unwrap(), 2);
        assert!(s.term(3).is_err());
    }
    #[test]
    fn refuses_identity_change_erasure_and_corruption() {
        let (_dir, mut node, layout) = setup();
        let (_, mut s, _) = open_all(&node, &layout).unwrap().pop().unwrap();
        s.persist(Some(&hard(1, 1)), &[entry(1, 1)], &Snapshot::default())
            .unwrap();
        let w = s.db.begin_write().unwrap();
        w.open_table(LOG)
            .unwrap()
            .insert(1, b"corrupt".as_slice())
            .unwrap();
        w.commit().unwrap();
        drop(s);
        assert!(open_all(&node, &layout).is_err());
        node.cluster = uuid::Uuid::new_v4();
        assert!(
            open_all(&node, &layout)
                .err()
                .unwrap()
                .to_string()
                .contains("fingerprint")
        );
        fs::remove_file(node.home.join("group-1.redb")).unwrap();
        assert!(Store::open(&node, &layout.groups[&1], false).is_err());
    }
}
