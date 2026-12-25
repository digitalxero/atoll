//! One bounded mTLS link in each direction. Verify the expected node certificate
//! and topology *before* writing a frame, including when reconnecting after DNS changes.
use super::store::MAX_SNAPSHOT;
use crate::{
    config::{GroupId, Layout, Node, Peer, Tls},
    schema::MAX_COMMAND,
};
use anyhow::{Context, Result, bail, ensure};
use protobuf::Message as _;
use raft::eraftpb::{Message, MessageType};
use rustls::pki_types::ServerName;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, TlsConnector, client::TlsStream};

const MAGIC: &[u8; 8] = b"ATOLL\0\0\x01";
const MAX_FRAME: usize = MAX_SNAPSHOT + 4096;
const BUDGET: usize = 64 * 1024 * 1024;
const CONNECT: Duration = Duration::from_secs(4);
const IO: Duration = Duration::from_secs(40);
pub type Jobs = JoinSet<Result<()>>;
pub type Inbox = BTreeMap<GroupId, mpsc::Sender<Signal>>;
pub enum Signal {
    Frame(Box<Message>, OwnedSemaphorePermit),
    Link { peer: u64, snapshot: bool, ok: bool },
}
struct Frame {
    group: GroupId,
    message: Message,
    _permit: OwnedSemaphorePermit,
}
struct Link {
    send: mpsc::Sender<Frame>,
    budget: Arc<Semaphore>,
}
pub struct Transport {
    links: BTreeMap<u64, Link>,
    node: u64,
    layout: Arc<Layout>,
}
impl Transport {
    pub fn start(
        jobs: &mut Jobs,
        node: Arc<Node>,
        layout: Arc<Layout>,
        tls: &Tls,
        socket: TcpListener,
        inboxes: Inbox,
        stop: watch::Receiver<bool>,
    ) -> Arc<Self> {
        let mut links = BTreeMap::new();
        let inboxes = Arc::new(inboxes);
        let connector = TlsConnector::from(tls.outgoing.clone());
        for peer in node.topology.peers.iter().filter(|p| p.id != node.node) {
            let (send, receive) = mpsc::channel(256);
            let link = Link {
                send,
                budget: Arc::new(Semaphore::new(BUDGET)),
            };
            links.insert(peer.id, link);
            jobs.spawn(sender(
                node.clone(),
                peer.clone(),
                connector.clone(),
                inboxes.clone(),
                receive,
                stop.clone(),
            ));
        }
        jobs.spawn(listener(
            node.clone(),
            layout.clone(),
            TlsAcceptor::from(tls.incoming.clone()),
            socket,
            inboxes,
            stop,
        ));
        Arc::new(Self {
            links,
            node: node.node,
            layout,
        })
    }
    pub fn send(&self, group: u64, m: Message) -> bool {
        if m.from != self.node || !self.layout.groups[&group].voters.contains(&m.to) {
            return false;
        }
        let Some(link) = self.links.get(&m.to) else {
            return false;
        };
        let bytes = m.compute_size() as usize;
        if bytes > MAX_FRAME {
            return false;
        }
        let Ok(permit) = link
            .budget
            .clone()
            .try_acquire_many_owned(bytes.min(BUDGET) as u32)
        else {
            return false;
        };
        link.send
            .try_send(Frame {
                group,
                message: m,
                _permit: permit,
            })
            .is_ok()
    }
}

async fn connect(
    node: &Node,
    peer: &Peer,
    connector: &TlsConnector,
) -> Result<TlsStream<TcpStream>> {
    let stream = TcpStream::connect(peer.endpoint(peer.raft)).await?;
    stream.set_nodelay(true)?;
    let mut stream = connector
        .connect(ServerName::try_from(peer.host.clone())?, stream)
        .await?;
    let tls = stream.get_ref().1;
    let cert = tls
        .peer_certificates()
        .and_then(|chain| chain.first())
        .context("missing server certificate")?;
    ensure!(
        node.pinned(peer.id, cert),
        "remote certificate pin mismatch"
    );
    let mut hello = Vec::from(*MAGIC);
    hello.extend_from_slice(&node.fingerprint());
    hello.extend_from_slice(&node.node.to_be_bytes());
    hello.extend_from_slice(&peer.id.to_be_bytes());
    stream.write_all(&hello).await?;
    stream.flush().await?;
    ensure!(
        stream.read_u8().await? == 1,
        "peer did not accept this layout"
    );
    Ok(stream)
}
async fn send_frame(stream: &mut TlsStream<TcpStream>, frame: &Frame) -> Result<()> {
    let payload = frame.message.write_to_bytes()?;
    let mut header = [0u8; 13];
    header[..8].copy_from_slice(&frame.group.to_be_bytes());
    header[8..12].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    let snapshot = frame.message.get_msg_type() == MessageType::MsgSnapshot;
    header[12] = u8::from(snapshot);
    stream.write_all(&header).await?;
    stream.write_all(&payload).await?;
    stream.flush().await?;
    if snapshot {
        ensure!(stream.read_u8().await? == 1, "snapshot rejected");
    }
    Ok(())
}
async fn sender(
    node: Arc<Node>,
    peer: Peer,
    connector: TlsConnector,
    inboxes: Arc<Inbox>,
    mut rx: mpsc::Receiver<Frame>,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let mut stream = None;
    loop {
        let frame = tokio::select! {
            _=stop.changed()=>break,
            next=rx.recv()=>match next{None=>break,Some(f)=>f}
        };
        let snapshot = frame.message.get_msg_type() == MessageType::MsgSnapshot;
        let transmit = async {
            if stream.is_none() {
                stream = Some(timeout(CONNECT, connect(&node, &peer, &connector)).await??);
            }
            timeout(IO, send_frame(stream.as_mut().unwrap(), &frame)).await?
        };
        let result = tokio::select! {_=stop.changed()=>break,result=transmit=>result};
        if result.is_err() || snapshot {
            let signal = Signal::Link {
                peer: peer.id,
                snapshot,
                ok: result.is_ok(),
            };
            let _ = inboxes[&frame.group].send(signal).await;
        }
        if let Err(error) = result {
            tracing::debug!(peer=peer.id,%error,"replication link unavailable");
            stream = None;
            // Drop queued frames on disconnect. Raft regenerates outstanding entries
            // from durable offsets. Never retry a stale control message indefinitely.
            let mut dropped = BTreeMap::new();
            while let Ok(stale) = rx.try_recv() {
                let snap = stale.message.get_msg_type() == MessageType::MsgSnapshot;
                *dropped.entry(stale.group).or_insert(false) |= snap;
            }
            for (group, snapshot) in dropped {
                let _ = inboxes[&group]
                    .send(Signal::Link {
                        peer: peer.id,
                        snapshot,
                        ok: false,
                    })
                    .await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    Ok(())
}
async fn listener(
    node: Arc<Node>,
    layout: Arc<Layout>,
    acceptor: TlsAcceptor,
    socket: TcpListener,
    inboxes: Arc<Inbox>,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let mut workers = JoinSet::new();
    let budget = Arc::new(Semaphore::new(2 * BUDGET));
    loop {
        tokio::select! {
            _=stop.changed()=>break,
            Some(_)=workers.join_next()=>{},
            result=socket.accept()=>{
                let (stream,_)=result?;
                if workers.len()>node.topology.peers.len()*3+8{continue}
                let node=node.clone();
                let layout=layout.clone();
                let acceptor=acceptor.clone();
                let inboxes=inboxes.clone();
                let budget=budget.clone();
                workers.spawn(async move{
                    if let Err(error)=receive(&node,&layout,acceptor,stream,&inboxes,budget).await{
                        tracing::debug!(%error,"replication connection closed");
                    }
                });
            }
        }
    }
    workers.shutdown().await;
    Ok(())
}
fn validate(m: &Message, from: u64, to: u64, snapshot: bool) -> Result<()> {
    use MessageType::*;
    ensure!(
        m.to == to && m.from == from,
        "unexpected sender or destination"
    );
    ensure!(
        snapshot == (m.get_msg_type() == MsgSnapshot) && snapshot == m.has_snapshot(),
        "unexpected snapshot"
    );
    match m.get_msg_type() {
        MsgHup | MsgBeat | MsgUnreachable | MsgSnapStatus | MsgCheckQuorum => {
            bail!("local-only Raft message")
        }
        MsgPropose | MsgAppend => {
            for entry in &m.entries {
                ensure!(
                    entry.get_entry_type() == raft::eraftpb::EntryType::EntryNormal
                        && entry.data.len() <= MAX_COMMAND
                        && entry.context.len() <= 32,
                    "invalid entry"
                );
            }
        }
        MsgReadIndex | MsgReadIndexResp => ensure!(
            m.entries.len() == 1 && m.entries[0].data.len() == 16,
            "invalid read index"
        ),
        _ => ensure!(m.entries.is_empty(), "unexpected entries"),
    }
    Ok(())
}
async fn receive(
    node: &Node,
    layout: &Layout,
    acceptor: TlsAcceptor,
    stream: TcpStream,
    inboxes: &Inbox,
    budget: Arc<Semaphore>,
) -> Result<()> {
    stream.set_nodelay(true)?;
    let (mut stream, from) = timeout(CONNECT, async {
        let mut stream = acceptor.accept(stream).await?;
        let mut hello = [0u8; 56];
        stream.read_exact(&mut hello).await?;
        let from = u64::from_be_bytes(hello[40..48].try_into()?);
        let cert = stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|chain| chain.first())
            .context("missing certificate")?;
        ensure!(
            hello[..8] == MAGIC[..]
                && hello[8..40] == node.fingerprint()
                && hello[48..] == node.node.to_be_bytes()
                && from != node.node
                && node.pinned(from, cert),
            "invalid peer identity"
        );
        stream.write_u8(1).await?;
        stream.flush().await?;
        Ok::<_, anyhow::Error>((stream, from))
    })
    .await??;
    loop {
        let group = timeout(IO, stream.read_u64()).await??;
        let tx = inboxes
            .get(&group)
            .context("node does not host replication group")?;
        ensure!(
            layout.groups[&group].voters.contains(&from),
            "sender outside group"
        );
        let length = timeout(IO, stream.read_u32()).await?? as usize;
        let snapshot = timeout(IO, stream.read_u8()).await?? != 0;
        ensure!(
            length > 0
                && length
                    <= if snapshot {
                        MAX_FRAME
                    } else {
                        MAX_COMMAND + 1024 * 1024
                    },
            "invalid replication frame size"
        );
        let permit = budget
            .clone()
            .acquire_many_owned(length.min(BUDGET) as u32)
            .await?;
        let mut frame = vec![0; length];
        timeout(IO, stream.read_exact(&mut frame)).await??;
        let message = Message::parse_from_bytes(&frame)?;
        validate(&message, from, node.node, snapshot)?;
        drop(frame);
        if tx
            .send(Signal::Frame(Box::new(message), permit))
            .await
            .is_err()
        {
            bail!("replica stopped")
        }
        if snapshot {
            stream.write_u8(1).await?;
            stream.flush().await?;
        }
    }
}
