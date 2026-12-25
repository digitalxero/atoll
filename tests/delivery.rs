#![forbid(unsafe_code)]
//! Measure a batch only after the receipt and every expected feed event agree.
use anyhow::{Context, Result, ensure};
use atoll_client::{Changes, Client, Kind, Mode, Outcome, Write};
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs, io,
    time::{Duration, Instant},
};
use tokio::{task::JoinSet, time::timeout};
use uuid::Uuid;

#[derive(Deserialize)]
struct Peer {
    url: String,
    writer: String,
    reader: String,
    ca: String,
}
#[derive(Deserialize)]
struct Setup {
    peers: [Peer; 3],
    buckets: [(String, u64); 3],
    depth: usize,
    seconds: u64,
}

async fn read(stream: &mut Changes, writes: &[Write<Value>], group: u64, start: u64) -> Result<()> {
    for (offset, w) in writes.iter().enumerate() {
        let change = stream.next().await.context("feed closed")??;
        ensure!(
            change.kind == Kind::Change
                && change.cursor.is_some()
                && change.table == "kv"
                && change.request_id == Some(w.request_id)
                && change.group == Some(group)
                && change.index == Some(start + offset as u64 + 1),
            "feed ordering, receipt or cursor mismatch"
        );
        let [entry] = change.changes.as_slice() else {
            anyhow::bail!("expected a single mutation")
        };
        ensure!(
            entry.table == "kv" && matches!(entry.mode, Mode::Upsert) && entry.rows == w.rows,
            "feed contents differ from write"
        );
    }
    Ok(())
}

struct Worker {
    writer: Client,
    feeds: [Changes; 3],
    bucket: String,
    group: u64,
}
impl Worker {
    async fn run(self, depth: usize, until: Instant) -> Result<(String, Vec<u64>)> {
        let Self {
            writer,
            feeds: [mut a, mut b, mut c],
            bucket,
            group,
        } = self;
        let mut latencies = Vec::new();
        let mut prev = 0;
        while Instant::now() < until {
            let begin = Instant::now();
            let value = format!("atoll-{:010}", latencies.len());
            let writes: Vec<_> = (0..depth)
                .map(|id| Write {
                    table: "kv".into(),
                    mode: Mode::Upsert,
                    rows: vec![json!({"bucket":bucket, "id":id.to_string(), "value":value})],
                    request_id: Uuid::new_v4(),
                    expect: None,
                })
                .collect();
            let (results, (), (), ()) = timeout(Duration::from_secs(15), async {
                tokio::try_join!(
                    writer.pipeline(&writes),
                    read(&mut a, &writes, group, prev),
                    read(&mut b, &writes, group, prev),
                    read(&mut c, &writes, group, prev),
                )
            })
            .await??;
            for receipt in results {
                let Outcome::Committed(r) = receipt else {
                    anyhow::bail!("rejected write")
                };
                prev += 1;
                ensure!(
                    r.index == prev && r.group == group && r.affected == 1,
                    "receipt mismatch"
                );
            }
            latencies.push(begin.elapsed().as_micros() as u64);
        }
        Ok((bucket, latencies))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let setup: Setup = serde_json::from_reader(io::stdin())?;
    let mut readers = Vec::new();
    for peer in &setup.peers {
        readers.push(Client::new(&peer.url, &peer.reader, &fs::read(&peer.ca)?)?);
    }
    let mut workers = Vec::new();
    for (peer, (bucket, group)) in setup.peers.iter().zip(setup.buckets) {
        let mut feeds = Vec::new();
        for reader in &readers {
            let mut stream = reader
                .changes_where("kv", json!({"bucket":bucket}), None, true)
                .await?;
            let ready = stream.next().await.context("missing initial cursor")??;
            ensure!(
                ready.kind == Kind::Ready && ready.cursor.is_some(),
                "expected empty bucket"
            );
            feeds.push(stream);
        }
        workers.push(Worker {
            writer: Client::new(&peer.url, &peer.writer, &fs::read(&peer.ca)?)?,
            feeds: feeds
                .try_into()
                .map_err(|_| anyhow::anyhow!("expected three feeds"))?,
            bucket,
            group,
        });
    }
    let mut jobs = JoinSet::new();
    let start = Instant::now();
    for w in workers {
        jobs.spawn(w.run(setup.depth, start + Duration::from_secs(setup.seconds)));
    }
    let mut counts = BTreeMap::new();
    let mut rounds = Vec::new();
    while let Some(job) = jobs.join_next().await {
        let (bucket, samples) = job??;
        ensure!(!samples.is_empty(), "worker did not send any writes");
        counts.insert(bucket, samples.len());
        rounds.extend(samples);
    }
    let elapsed = start.elapsed().as_secs_f64();
    rounds.sort_unstable();
    let percentile = |p: usize| rounds[(rounds.len() - 1) * p / 100] as f64 / 1000.0;
    let n = rounds.len() * setup.depth;
    println!(
        "{}",
        json!({
            "mode":"upsert","transport":"HTTPS and SSE","peers":3,"shards":3,"workers":3,
            "subscriptions":9,"events_per_write":3,"transactions_per_request":setup.depth,
            "rows_per_transaction":1,"requests":rounds.len(),"bucket_requests":counts,
            "commits":n,"acknowledged_rows":n,"verified_events":n*3,"seconds":elapsed,
            "transactions_per_second":n as f64/elapsed,"events_per_second":(3*n) as f64/elapsed,
            "round_milliseconds":{"p50":percentile(50),"p95":percentile(95),"p99":percentile(99),"max":percentile(100)}
        })
    );
    Ok(())
}
