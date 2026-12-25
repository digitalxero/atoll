//! Each voter owns a private log, index and state machine on one thread.
//! Tokio channels carry requests. No mutable database state is shared.
use super::{
    state::{Action, Event, Machine, Receipt, Transaction},
    store::Store,
    transport::{Signal, Transport},
};
use crate::{
    config::{Group, Layout, Node},
    error::{Fault, Result as DbResult},
    schema::MAX_COMMAND,
};
use anyhow::{Context, Result, ensure};
use raft::{
    Config, RawNode, SnapshotStatus,
    eraftpb::{Entry, EntryType, Message, MessageType},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast, mpsc, oneshot, watch};
use uuid::Uuid;

const BACKLOG: usize = 2048;
const MAX_PENDING_BYTES: usize = 64 * 1024 * 1024;
const MAX_PER_ROUND: usize = 128;

type Evaluate = Box<dyn FnOnce(DbResult<&Machine>) + Send>;
type Reply<T> = oneshot::Sender<DbResult<T>>;
struct Proposal {
    until: Instant,
    tx: Reply<Vec<DbResult<Receipt>>>,
    _permit: OwnedSemaphorePermit,
}
struct Read {
    until: Instant,
    at: Option<u64>,
    evaluate: Evaluate,
}
enum Request {
    Write(Vec<u8>, Proposal),
    Read(Read),
    Checkpoint(Reply<u64>),
    Transfer(u64, Reply<()>),
}
#[derive(Clone, Debug)]
pub enum Notice {
    Change(Arc<Event>),
    Pipeline(Arc<Vec<Arc<Event>>>),
    Reset,
}
#[derive(Clone, Default, Debug, Serialize)]
pub struct Status {
    pub id: u64,
    pub voters: Vec<u64>,
    pub leader: Option<u64>,
    pub term: u64,
    pub committed: u64,
    pub applied: u64,
    pub checkpoint: u64,
    pub log_bytes: u64,
    pub revision: u64,
    pub rows: usize,
    pub data_bytes: usize,
    pub data_limit: usize,
    pub rows_written: u64,
    pub transactions: u64,
    pub queue: usize,
    pub pending: usize,
    pub subscriptions: usize,
    pub elections: u64,
    pub replication_lag: BTreeMap<u64, u64>,
}

pub(super) struct Handle {
    requests: mpsc::Sender<Request>,
    timeout: Duration,
    budget: Arc<Semaphore>,
    pub status: watch::Receiver<Status>,
    pub events: broadcast::Sender<Notice>,
}
impl Handle {
    async fn ask<T>(&self, command: impl FnOnce(Reply<T>) -> Request) -> DbResult<T> {
        let (tx, rx) = oneshot::channel();
        self.requests
            .try_send(command(tx))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Closed(_) => Fault::unavailable(),
                mpsc::error::TrySendError::Full(_) => Fault::overloaded(),
            })?;
        tokio::time::timeout(self.timeout, rx)
            .await
            .map_err(|_| Fault::unavailable())?
            .map_err(|_| Fault::unavailable())?
    }
    pub async fn write(&self, frames: Vec<Vec<u8>>) -> DbResult<Vec<DbResult<Receipt>>> {
        let slices = frames.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let data = postcard::to_stdvec(&slices).map_err(|_| Fault::internal())?;
        drop(frames);
        if data.len() > MAX_COMMAND {
            return Err(Fault::too_large());
        }
        let permit = self
            .budget
            .clone()
            .try_acquire_many_owned(data.len() as u32)
            .map_err(|_| Fault::overloaded())?;
        self.ask(|tx| {
            Request::Write(
                data,
                Proposal {
                    until: Instant::now() + self.timeout,
                    tx,
                    _permit: permit,
                },
            )
        })
        .await
    }
    pub async fn read<T: Send + 'static>(
        &self,
        func: impl FnOnce(&Machine) -> DbResult<T> + Send + 'static,
    ) -> DbResult<T> {
        self.ask(|tx| {
            Request::Read(Read {
                until: Instant::now() + self.timeout,
                at: None,
                evaluate: Box::new(move |result| {
                    if !tx.is_closed() {
                        let _ = tx.send(result.and_then(func));
                    }
                }),
            })
        })
        .await
    }
    pub async fn checkpoint(&self) -> DbResult<u64> {
        self.ask(Request::Checkpoint).await
    }
    pub async fn transfer(&self, to: u64) -> DbResult<()> {
        self.ask(|tx| Request::Transfer(to, tx)).await
    }
}
pub(super) struct Replica {
    group: Group,
    node: Arc<Node>,
    layout: Arc<Layout>,
    raw: RawNode<Store>,
    machine: Machine,
    applied: u64,
    status: watch::Sender<Status>,
    events: broadcast::Sender<Notice>,
    requests: mpsc::Receiver<Request>,
    inbound: mpsc::Receiver<Signal>,
    writes: HashMap<Uuid, Proposal>,
    reads: HashMap<Uuid, Read>,
    elections: u64,
    last_leader: u64,
}
impl Replica {
    pub fn new(
        node: Arc<Node>,
        layout: Arc<Layout>,
        group: Group,
        store: Store,
        machine: Machine,
    ) -> Result<(Self, Handle, mpsc::Sender<Signal>)> {
        let applied = store.index();
        let cfg = Config {
            id: node.node,
            applied,
            election_tick: 12,
            heartbeat_tick: 2,
            max_size_per_msg: MAX_COMMAND as u64,
            max_inflight_msgs: 16,
            max_uncommitted_size: MAX_PENDING_BYTES as u64,
            max_committed_size_per_ready: 16 * 1024 * 1024,
            check_quorum: true,
            pre_vote: true,
            ..Default::default()
        };
        // Never log opaque Raft messages. Their debug output includes application rows.
        let raw = RawNode::new(&cfg, store, &slog::Logger::root(slog::Discard, slog::o!()))?;
        let (inbox, inbound) = mpsc::channel(512);
        let (send, requests) = mpsc::channel(BACKLOG);
        let (status, rx) = watch::channel(Status {
            id: group.id,
            voters: group.voters.clone(),
            ..Status::default()
        });
        let (events, _) = broadcast::channel(128);
        let handle = Handle {
            requests: send,
            status: rx,
            events: events.clone(),
            budget: Arc::new(Semaphore::new(MAX_PENDING_BYTES)),
            timeout: Duration::from_millis(node.request_timeout_ms),
        };
        let replica = Self {
            group,
            node,
            layout,
            raw,
            machine,
            applied,
            status,
            events,
            requests,
            inbound,
            writes: HashMap::new(),
            reads: HashMap::new(),
            elections: 0,
            last_leader: 0,
        };
        Ok((replica, handle, inbox))
    }
    fn update_status(&mut self) {
        let r = &self.raw.raft;
        let leader = r.leader_id;
        if leader != self.last_leader {
            if leader != 0 {
                self.elections += 1;
            }
            tracing::info!(
                group = self.group.id,
                term = r.term,
                leader,
                "placement leader changed"
            );
            self.last_leader = leader;
        }
        let mut lag = BTreeMap::new();
        if leader == self.node.node {
            for id in &self.group.voters {
                if let Some(progress) = r.prs().get(*id) {
                    lag.insert(*id, self.applied.saturating_sub(progress.matched));
                }
            }
        }
        self.status.send_replace(Status {
            id: self.group.id,
            voters: self.group.voters.clone(),
            leader: (leader != 0).then_some(leader),
            term: r.term,
            committed: self.raw.store().commit(),
            applied: self.applied,
            checkpoint: self.raw.store().index(),
            log_bytes: self.raw.store().bytes,
            revision: self.machine.revision,
            rows: self.machine.count(),
            data_bytes: self.machine.data_bytes,
            data_limit: super::state::MAX_DATA_BYTES,
            rows_written: self.machine.rows_written,
            transactions: self.machine.tx_count,
            queue: self.requests.len(),
            pending: self.writes.len() + self.reads.len(),
            subscriptions: self.events.receiver_count(),
            elections: self.elections,
            replication_lag: lag,
        });
    }
    fn link(&mut self, peer: u64, snapshot: bool, ok: bool) {
        if snapshot {
            self.raw.report_snapshot(
                peer,
                if ok {
                    SnapshotStatus::Finish
                } else {
                    SnapshotStatus::Failure
                },
            );
        }
        if !ok {
            self.raw.report_unreachable(peer);
        }
    }
    fn step(&mut self, signal: Signal) {
        match signal {
            Signal::Link { peer, snapshot, ok } => self.link(peer, snapshot, ok),
            Signal::Frame(frame, _permit) => {
                let from = frame.from;
                if let Err(error) = self.raw.step(*frame) {
                    tracing::debug!(group=self.group.id,from,%error,"outdated Raft message");
                }
            }
        }
    }
    fn request(&mut self, request: Request) -> Result<()> {
        match request {
            Request::Read(read) => {
                if self.raw.raft.leader_id == 0 || Instant::now() >= read.until {
                    (read.evaluate)(Err(Fault::unavailable()));
                } else if self.reads.len() >= BACKLOG {
                    (read.evaluate)(Err(Fault::overloaded()));
                } else {
                    let key = Uuid::new_v4();
                    self.raw.read_index(key.as_bytes().to_vec());
                    self.reads.insert(key, read);
                }
            }
            Request::Write(data, proposal) => {
                let key = Uuid::new_v4();
                if self.writes.len() >= BACKLOG {
                    let _ = proposal.tx.send(Err(Fault::overloaded()));
                } else if self.raw.raft.leader_id == 0
                    || Instant::now() >= proposal.until
                    || self.raw.propose(key.as_bytes().to_vec(), data).is_err()
                {
                    let _ = proposal.tx.send(Err(Fault::unavailable()));
                } else {
                    self.writes.insert(key, proposal);
                }
            }
            Request::Checkpoint(tx) => {
                let index = self.raw.mut_store().compact(self.applied, &self.machine)?;
                let _ = tx.send(Ok(index));
            }
            Request::Transfer(to, tx) => {
                let response = if self.raw.raft.leader_id != self.node.node {
                    Err(Fault::invalid("request transfer on the current leader"))
                } else if to == self.node.node || !self.group.voters.contains(&to) {
                    Err(Fault::invalid("choose another voter in the group"))
                } else {
                    self.raw.transfer_leader(to);
                    Ok(())
                };
                let _ = tx.send(response);
            }
        }
        Ok(())
    }
    fn apply(&mut self, entries: Vec<Entry>) -> Result<()> {
        for entry in entries {
            ensure!(
                entry.index == self.applied + 1
                    && entry.entry_type.enum_value() == Ok(EntryType::EntryNormal)
                    && entry.index <= self.raw.store().commit(),
                "invalid committed entry"
            );
            self.applied = entry.index;
            if entry.data.is_empty() {
                continue;
            }
            let (frames, tail): (Vec<&[u8]>, _) = postcard::take_from_bytes(&entry.data)?;
            ensure!(
                tail.is_empty() && (1..=super::state::MAX_PIPELINE).contains(&frames.len()),
                "invalid committed frame"
            );
            let mut outcomes = Vec::with_capacity(frames.len());
            let mut changes = Vec::new();
            let mut reset = false;
            for frame in frames {
                let (tx, rest): (Transaction, &[u8]) =
                    postcard::take_from_bytes(frame).context("invalid committed data")?;
                ensure!(rest.is_empty(), "trailing transaction data");
                let drop = matches!(&tx.action,Action::Schema{drop,..} if !drop.is_empty());
                // Revisions count successful transactions, not Raft frames.
                // Isolated failures and repeated IDs do not advance the cursor.
                let revision = self
                    .machine
                    .revision
                    .checked_add(1)
                    .context("revision overflow")?;
                let result = self.machine.apply(
                    &self.layout,
                    self.group.id,
                    revision,
                    tx,
                    Sha256::digest(frame).into(),
                    frame.len(),
                );
                if let Some(event) = result.event {
                    changes.push(event);
                }
                reset |= drop && self.machine.revision == revision;
                outcomes.push(result.receipt);
            }
            if reset {
                let _ = self.events.send(Notice::Reset);
            } else if changes.len() == 1 {
                let _ = self
                    .events
                    .send(Notice::Change(changes.pop().expect("one event")));
            } else if !changes.is_empty() {
                let _ = self.events.send(Notice::Pipeline(Arc::new(changes)));
            }
            if let Ok(key) = Uuid::from_slice(&entry.context)
                && let Some(proposal) = self.writes.remove(&key)
            {
                let _ = proposal.tx.send(Ok(outcomes));
            }
        }
        Ok(())
    }
    fn dispatch(&mut self, transport: &Transport, messages: Vec<Message>) {
        for msg in messages {
            let (peer, snapshot) = (msg.to, msg.msg_type() == MessageType::MsgSnapshot);
            if !transport.send(self.group.id, msg) {
                self.link(peer, snapshot, false);
            }
        }
    }
    fn flush(&mut self, transport: &Transport) -> Result<()> {
        while self.raw.has_ready() {
            let mut ready = self.raw.ready();
            let next = if !ready.snapshot().is_empty() {
                Some(
                    self.raw
                        .store()
                        .decode(ready.snapshot(), &self.layout, self.group.id)?,
                )
            } else {
                None
            };
            self.raw
                .mut_store()
                .persist(ready.hs(), ready.entries(), ready.snapshot())?;
            if let Some(machine) = next {
                self.machine = machine;
                self.applied = self.raw.store().index();
                let _ = self.events.send(Notice::Reset);
            }
            let mut send = ready.take_messages();
            send.extend(ready.take_persisted_messages());
            for state in ready.take_read_states() {
                if let Ok(id) = Uuid::from_slice(&state.request_ctx)
                    && let Some(read) = self.reads.get_mut(&id)
                {
                    read.at = Some(state.index);
                }
            }
            self.apply(ready.take_committed_entries())?;
            let mut light = self.raw.advance(ready);
            if let Some(commit) = light.commit_index() {
                self.raw.mut_store().mark_committed(commit)?;
            }
            send.extend(light.take_messages());
            self.apply(light.take_committed_entries())?;
            self.raw.advance_apply();
            self.dispatch(transport, send);
        }
        let now = Instant::now();
        let complete = self
            .reads
            .extract_if(|_, r| r.until <= now || r.at.is_some_and(|at| at <= self.applied));
        for (_, read) in complete {
            (read.evaluate)(if read.until <= now {
                Err(Fault::unavailable())
            } else {
                Ok(&self.machine)
            });
        }
        self.writes
            .retain(|_, p| p.until > now && !p.tx.is_closed());
        if self.raw.store().bytes >= self.node.checkpoint_bytes
            && self.applied > self.raw.store().index()
        {
            self.raw.mut_store().compact(self.applied, &self.machine)?;
        }
        self.update_status();
        Ok(())
    }
    pub async fn run(
        mut self,
        transport: Arc<Transport>,
        mut stop: watch::Receiver<bool>,
    ) -> Result<()> {
        self.flush(&transport)?;
        let mut ticks = tokio::time::interval(Duration::from_millis(self.node.tick_ms));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut start = if self.group.voters.len() == 1 { 1 } else { 4 };
        loop {
            if *stop.borrow() {
                break;
            }
            tokio::select! {
                biased;
                _=stop.changed()=>break,
                _=ticks.tick()=>{
                    self.raw.tick();
                    if start>0{
                        start-=1;
                        if start==0&&self.node.node==self.group.primary_hint&&self.raw.raft.leader_id==0{self.raw.campaign()?;}
                    }
                },
                Some(signal)=self.inbound.recv()=>self.step(signal),
                Some(request)=self.requests.recv()=>self.request(request)?,
            }
            for _ in 0..MAX_PER_ROUND {
                let mut any = false;
                if let Ok(signal) = self.inbound.try_recv() {
                    self.step(signal);
                    any = true;
                }
                if let Ok(request) = self.requests.try_recv() {
                    self.request(request)?;
                    any = true;
                }
                if !any {
                    break;
                }
            }
            self.flush(&transport)?;
        }
        Ok(())
    }
}
