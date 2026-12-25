use super::{client, print};
use anyhow::{Result, ensure};
use atoll::config::{Node, stripe};
use atoll_client::{Mode, Outcome, Write};
use serde::Serialize;
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::task::JoinSet;
use uuid::Uuid;
#[derive(clap::Args)]
pub(super) struct Options {
    /// Additional client directories for concurrent writes through multiple peers.
    #[arg(long = "also")]
    more: Vec<PathBuf>,
    #[arg(long, default_value_t = 12)]
    workers: usize,
    #[arg(long, default_value_t = 1024)]
    batch: usize,
    /// Independent transactions in one HTTPS request and replicated frame.
    #[arg(long, default_value_t = 1)]
    pipeline: usize,
    #[arg(long, default_value_t = 10)]
    seconds: u64,
    /// Insert new keys on every request. By default update a fixed working set.
    #[arg(long)]
    insert: bool,
}
#[derive(Serialize)]
struct Row<'a> {
    bucket: &'a str,
    id: i64,
    value: &'a str,
}
pub(super) async fn run(home: &Path, options: Options) -> Result<()> {
    let Options {
        more,
        workers,
        batch,
        pipeline,
        seconds,
        insert,
    } = options;
    ensure!(
        (1..=512).contains(&workers)
            && (1..=65536).contains(&batch)
            && (1..=2048).contains(&pipeline)
            && batch * pipeline <= 65536
            && (1..=86400).contains(&seconds)
            && workers > more.len(),
        "invalid workers, batch size or duration"
    );
    let node = Node::load(home)?;
    let shards = node
        .topology
        .tables
        .iter()
        .find(|t| t.name == "kv")
        .ok_or_else(|| anyhow::anyhow!("requires the example kv table"))?
        .shards;
    let mut clients = vec![client(home, false)?];
    for path in more {
        ensure!(
            Node::load(&path)?.fingerprint() == node.fingerprint(),
            "different clusters"
        );
        clients.push(client(&path, false)?);
    }
    for client in &clients {
        ensure!(client.status().await?["ready"] == true, "peer is not ready")
    }
    let id = Uuid::new_v4().simple().to_string();
    let mut jobs = JoinSet::new();
    let start = Instant::now();
    for worker in 0..workers {
        let client = clients[worker % clients.len()].clone();
        let bucket = (0..)
            .map(|i| format!("bench-{}-{worker}-{i}", &id[..10]))
            .find(|s| usize::from(stripe(s, shards)) == worker % usize::from(shards))
            .unwrap();
        jobs.spawn(async move {
            let mut times = Vec::new();
            let mut count = 0;
            while start.elapsed() < Duration::from_secs(seconds) {
                let begin = Instant::now();
                let value = format!("atoll-{:010}", times.len());
                let first = if insert { count } else { 0 };
                let rows = |start: usize| {
                    (start..start + batch)
                        .map(|id| Row {
                            bucket: &bucket,
                            id: id as i64,
                            value: &value,
                        })
                        .collect::<Vec<_>>()
                };
                let mode = if insert { Mode::Insert } else { Mode::Upsert };
                if pipeline == 1 {
                    let key = Uuid::new_v4();
                    let receipt = client.write_with_id("kv", mode, &rows(first), key).await?;
                    ensure!(receipt.id == key, "mismatched receipt");
                    ensure!(receipt.affected == batch as u64, "incorrect write count");
                } else {
                    let writes = (0..pipeline)
                        .map(|i| Write {
                            table: "kv".into(),
                            mode: mode.clone(),
                            rows: rows(first + i * batch),
                            request_id: Uuid::new_v4(),
                            expect: None,
                        })
                        .collect::<Vec<_>>();
                    let mut prev = 0;
                    for outcome in client.pipeline(&writes).await? {
                        match outcome {
                            Outcome::Committed(r) => {
                                ensure!(
                                    r.affected == batch as u64 && r.index > prev,
                                    "incorrect write count or order"
                                );
                                prev = r.index;
                            }
                            Outcome::Rejected { code, message, .. } => {
                                anyhow::bail!("{code} {message}")
                            }
                        }
                    }
                }
                count += batch * pipeline;
                times.push(begin.elapsed().as_micros() as u64);
            }
            Ok::<_, anyhow::Error>((bucket, times))
        });
    }
    let mut times = Vec::new();
    let mut buckets = std::collections::BTreeMap::new();
    while let Some(result) = jobs.join_next().await {
        let (bucket, measurements) = result??;
        buckets.insert(bucket, measurements.len());
        times.extend(measurements);
    }
    let elapsed = start.elapsed().as_secs_f64();
    ensure!(!times.is_empty(), "no commits");
    times.sort_unstable();
    let percentile = |p: usize| times[(times.len() - 1) * p / 100] as f64 / 1000.;
    let commits = times.len() * pipeline;
    print(json!({
        "transport":"https/json", "peers":clients.len(), "workers":workers,
        "rows_per_transaction":batch, "transactions_per_request":pipeline,
        "requests":times.len(),"bucket_requests":buckets, "mode":if insert{"insert"}else{"upsert"},
        "seconds":elapsed, "acknowledged_rows":commits*batch, "commits":commits,
        "rows_per_second":(commits*batch) as f64/elapsed,
        "transactions_per_second":commits as f64/elapsed,
        "request_milliseconds":{"p50":percentile(50),"p95":percentile(95),
            "p99":percentile(99),"max":percentile(100)}
    }))
}
