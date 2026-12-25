#![forbid(unsafe_code)]
use atoll::{
    config::{self, Node, Tls, Topology},
    engine::{Action, Batch, Database, Jobs, Mode, Notice, Transaction},
};
use serde_json::json;
use std::{fs, net::TcpListener, path::Path, sync::Arc, time::Duration};
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};
use uuid::Uuid;

struct Voter {
    db: Arc<Database>,
    shutdown: watch::Sender<bool>,
    jobs: Jobs,
}
impl Voter {
    async fn start(root: &Path, id: u64) -> Self {
        let mut n = Node::load(&root.join(format!("node-{id}"))).unwrap();
        n.tick_ms = 35;
        n.request_timeout_ms = 1600;
        let tls = Tls::load(&n).unwrap();
        let mut jobs = Jobs::new();
        let (shutdown, stop) = watch::channel(false);
        let db = Database::start(Arc::new(n), &tls, &mut jobs, stop)
            .await
            .unwrap();
        Self { db, shutdown, jobs }
    }
    async fn stop(mut self) {
        self.shutdown.send_replace(true);
        while let Some(job) = self.jobs.join_next().await {
            job.unwrap().unwrap();
        }
    }
    async fn healthy(&mut self) {
        for _ in 0..120 {
            if let Some(job) = self.jobs.try_join_next() {
                panic!("unexpected exit: {job:?}")
            }
            if self.db.ready().await.is_ok() {
                return;
            }
            sleep(Duration::from_millis(30)).await;
        }
        panic!("no quorum: {:?}", self.db.status())
    }
    async fn scan(&self) -> Vec<String> {
        let t = self.db.schema("orders").await.unwrap();
        let parts = self.db.select(t, vec![], 100).await.unwrap();
        let mut out = parts
            .into_iter()
            .flat_map(|p| p.rows)
            .map(|r| r[4].clone().unwrap())
            .collect::<Vec<_>>();
        out.sort();
        out
    }
}
fn prepare(count: u16) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mut top = Topology::local(count, 9000).unwrap();
    let mut listeners = vec![];
    for peer in &mut top.peers {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        peer.raft = listener.local_addr().unwrap().port();
        listeners.push(listener);
    }
    config::provision(dir.path(), top, "127.0.0.1".parse().unwrap()).unwrap();
    dir
}
fn order(db: &Database, tenant: &str, id: i64, status: &str) -> Transaction {
    let row = Arc::new(
        db.layout.schemas["orders"]
            .json_row(
                &json!({"customer_id":tenant,"id":id,"status":status}),
                false,
            )
            .unwrap(),
    );
    Transaction::write(vec![Batch {
        table: "orders".into(),
        mode: Mode::Insert,
        rows: vec![row],
    }])
}
fn disk_contains(root: &Path, needle: &str) -> bool {
    root.read_dir()
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|s| s == "redb"))
        .any(|p| {
            fs::read(p)
                .unwrap()
                .windows(needle.len())
                .any(|w| w == needle.as_bytes())
        })
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_writers_honor_placement_replay_and_recover_after_leader_loss() {
    let dir = prepare(3);
    let path = dir.path();
    let (mut a, mut b, mut c) = tokio::join!(
        Voter::start(path, 1),
        Voter::start(path, 2),
        Voter::start(path, 3)
    );
    tokio::join!(a.healthy(), b.healthy(), c.healthy());
    let t = a.db.schema("orders").await.unwrap();
    let mut stream = a.db.subscribe(t.clone(), None, true).await.unwrap();
    assert_eq!(stream.len(), 1);
    let since = [(1, stream[0].revision)].into_iter().collect();
    let secret = format!("forbidden-{}", Uuid::new_v4());
    let restricted = order(&b.db, "x", 17, &secret);
    assert_eq!(
        a.db.commit(restricted.clone()).await.unwrap_err().code,
        "42501"
    );
    let receipt = b.db.commit(restricted.clone()).await.unwrap();
    assert_eq!(c.db.commit(restricted.clone()).await.unwrap(), receipt);
    assert_eq!(
        b.db.commit(order(&b.db, "x", 17, "duplicate"))
            .await
            .unwrap_err()
            .code,
        "23505"
    );
    let mut mixed = order(&b.db, "z", 2, "not-inserted");
    if let (Action::Apply(items), Action::Apply(other)) = (&mut mixed.action, restricted.action) {
        items.extend(other)
    }
    assert_eq!(b.db.commit(mixed).await.unwrap_err().code, "0A000");
    assert!(a.scan().await.is_empty());
    assert_eq!(c.scan().await.as_slice(), std::slice::from_ref(&secret));
    assert!(stream[0].incoming.try_recv().is_err());
    let (aa, bb, cc) = tokio::join!(
        a.db.commit(order(&a.db, "public", 1, "A")),
        b.db.commit(order(&b.db, "public", 2, "B")),
        c.db.commit(order(&c.db, "public", 3, "C"))
    );
    for response in [aa, bb, cc] {
        assert_eq!(response.unwrap().affected, 1)
    }
    for _ in 0..3 {
        let notice = timeout(Duration::from_secs(2), stream[0].incoming.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(notice, Notice::Change(_)));
    }
    assert_eq!(a.scan().await, ["A", "B", "C"]);
    assert_eq!(
        a.db.subscribe(t.clone(), Some(since), false).await.unwrap()[0]
            .history
            .len(),
        3
    );
    let mut voters = vec![a, b, c];
    let leader = voters[0].db.status()[0].leader.unwrap();
    let stopped = voters.remove(leader as usize - 1);
    stopped.stop().await;
    let poll = async {
        loop {
            if voters
                .iter()
                .all(|v| v.db.status()[0].leader.is_some_and(|id| id != leader))
                && voters[0].db.revision(1).await.is_ok()
            {
                break;
            }
            sleep(Duration::from_millis(40)).await;
        }
    };
    timeout(Duration::from_secs(10), poll).await.unwrap();
    let db = &voters[0].db;
    db.commit(order(db, "public", 4, "D")).await.unwrap();
    for v in &voters {
        v.db.revision(1).await.unwrap();
        v.db.checkpoint().await.unwrap();
    }
    db.commit(order(db, "public", 5, "E")).await.unwrap();
    let mut back = Voter::start(path, leader).await;
    back.healthy().await;
    let mut rows = back.scan().await;
    rows.retain(|s| s != &secret);
    assert_eq!(rows, ["A", "B", "C", "D", "E"]);
    back.stop().await;
    voters.pop().unwrap().stop().await;
    let last = voters.pop().unwrap();
    assert!(
        last.db
            .commit(order(&last.db, "public", 6, "no-quorum"))
            .await
            .is_err()
    );
    assert!(last.db.revision(1).await.is_err());
    last.stop().await;
    assert!(!path.join("node-1/group-2.redb").exists());
    assert!(!disk_contains(&path.join("node-1"), &secret));
    assert!(disk_contains(&path.join("node-2"), &secret));
    assert!(disk_contains(&path.join("node-3"), &secret));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_preserves_receipts_and_optimistic_writes_conflict() {
    let dir = prepare(1);
    let mut v = Voter::start(dir.path(), 1).await;
    v.healthy().await;
    let tx = order(&v.db, "alice", 1, "once");
    let mut other = order(&v.db, "alice", 2, "stale");
    other.expect = Some(v.db.revision(1).await.unwrap());
    let ok = v.db.commit(tx.clone()).await.unwrap();
    assert_eq!(v.db.commit(other).await.unwrap_err().code, "40001");
    v.stop().await;
    let mut v = Voter::start(dir.path(), 1).await;
    v.healthy().await;
    assert_eq!(v.db.commit(tx).await.unwrap(), ok);
    assert_eq!(v.scan().await, ["once"]);
    v.stop().await;
}
