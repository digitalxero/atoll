# Measure committed writes

Our target is 300,000 writes per second through the native API. Throughput depends on workload, batching, hardware, disk latency, replication distance and the number of active subscriptions. Measure your own latency budget before choosing a pipeline depth.

## Reproduce a run

Use an idle Linux x86-64 machine with Python 3.11 or later, spare local disk, memory for three full replicas and the source checkout matching the [verified executable](./install.md). Run from the checkout root. The harness creates its own local cluster, writes synthetic data, kills all three processes and removes the temporary cluster on exit. It does not connect to an existing deployment.

```sh
export ATOLL_BIN="$(command -v atoll)"
python3 tests/benchmark.py --insert --seconds 10 --workers 18 --shards 6 \
  --batch 1 --pipeline 1024 --out .dev/insert.json
```

Each worker sends requests sequentially over HTTPS. Workers are distributed across all three entry points. Each request carries 1,024 one-row operations with separate IDs and outcomes sharing a replication round. The six shards have three voters each. The default harness runs the clients and voters on one host over loopback TLS with synchronous storage.

To isolate the cost of an independent network round trip per transaction, use

```sh
python3 tests/benchmark.py --insert --seconds 10 --workers 18 --shards 6 \
  --batch 1 --pipeline 1 --out .dev/single.json
```

For a longer steady workload with a fixed working set, omit `--insert`. Upserts replace earlier values. To measure bulk loading, use `--batch 1024 --pipeline 1` for 1,024 rows in **one** atomic transaction. Report rows and transactions separately.

## Include delivery to subscribers

Use a [verified download](./release.md) in `.dev/download` and a Rust toolchain. Run

```sh
task bench:delivery -- --seconds 60 --depth 1024
```

The [delivery test](../tests/delivery.py) compiles a [consumer](../tests/delivery.rs) with the packaged Rust client and its lockfile. Three workers write different buckets, one per shard. Each worker waits for the receipt of every one-row upsert and the corresponding event on all three peers before starting another request. Nine subscriptions check keys, values, request IDs, group numbers, revision order and cursor presence. A reset or skipped event fails the test. The final contents of each voter are verified after a forced restart.

The report in `.dev/delivery.json` measures the complete round, including client validation. It counts each transaction once and each delivery separately. This workload uses a fixed set of keys and includes client work on the same machine.

## Read the results

The signed [release manifest](./install.md) covers `traffic.json` from GitLab CI. That short recovery test uses six workers, three shards and 128 independent inserts per request. The publisher verifies its binary digest, all three voter counts and the restored rows before signing. Use the longer commands above for load testing on your own hardware.

- `requests` counts completed HTTPS requests. `commits` counts acknowledged transactions. `acknowledged_rows` counts the affected rows.
- `seconds` includes the time to drain work that started before the deadline. Latency percentiles measure entire requests. A pipelined operation waits for that request's result.
- Before shutdown, the harness reconciles transaction and row counts on every voter. It then sends SIGKILL, restarts all three processes and compares per-shard row counts, logical revisions and SHA-256 values against contents computed independently from the client's write sequence.
- JSON is written only after recovery checks succeed. `sha256` identifies the executable. The timed section excludes bootstrap and recovery. Use a filesystem with real durable storage. Record CPU, disk, memory, cache conditions and competing workloads.

## Scope of a result

A local benchmark cannot predict write latency over a geographic quorum. A depth of 1,024 is suitable for throughput testing when many independent writes are available. A single synchronous application request has a different cost. The benchmark does not include cross-cloud networking, production data shapes, a subscriber fanout load or an equivalent SpacetimeDB run. Test those separately. The [harness](../tests/benchmark.py) and [load generator](../crates/atoll/src/bin/atoll/bench.rs) describe the exact workload.
