# Measure committed writes

Our target is 300,000 writes per second through the native API. Throughput depends on workload, batching, hardware, disk latency, replication distance and the number of active subscriptions. Measure your own latency budget before choosing a pipeline depth.

## Preview measurements

Three Atoll peers on one Linux host used the [published v0.1.0-preview.1 executable](https://gitlab.com/digitalxero/atoll/-/releases/v0.1.0-preview.1), synchronous disk storage and loopback TLS. Every transaction wrote one row. The insert results report median throughput and median request p95 from three ten-second runs at each depth. The summary includes one completed minute per upsert workload.

| Workload | Writes/s | Range in writes/s | Request p95 |
| --- | ---: | ---: | ---: |
| Single insert | 1,910 | 1,905 to 1,962 | 14.00 ms |
| Pipelined inserts | 388,474 | 388,279 to 410,428 | 118.24 ms |
| Steady upserts | 620,139 | One run | 38.78 ms |
| Upserts with delivery | 57,953 | One run | 60.70 ms |

The first test sent one insert per request. The other tests sent 1,024 independent operations per request. The last row includes waiting for all three deliveries of each change. Nine subscriptions verified 173,859 events/s. All eight reported runs passed crash recovery and per-shard data checks.

**An earlier delivery run stopped with `57P03`** (quorum unavailable or request expired). Its outcome is unknown. The summary shows the completed repeat. [Two diagnostic runs](../benchmarks/v0.1.0-preview.1/README.md#an-interrupted-subscription-run) also completed, including one with a leader change. The cause of the initial error remains undetermined.

In a separate test, three Debian VMs on the same host sustained 129,094 inserts/s over a virtual network. Each guest ran two virtual CPUs and three client workers. All three voters recovered every row after a forced stop.

See [the reports, hardware and reproduction steps](../benchmarks/v0.1.0-preview.1/README.md). These are native API measurements on one machine. They do not measure cross-cloud latency or compare Atoll directly with another database.

## Reproduce a run

Use an idle Linux x86-64 machine with Python 3.11 or later, spare local disk, memory for three full replicas and the source checkout matching the [verified executable](./install.md). Run from the checkout root. The harness creates its own local cluster, writes synthetic data, kills all three processes and removes the temporary cluster on exit. It does not connect to an existing deployment.

```sh
export ATOLL_BIN="$(command -v atoll)"
python3 tests/benchmark.py --insert --seconds 10 --workers 18 --shards 6 \
  --batch 1 --pipeline 1024 --out .dev/insert.json
```

Each worker sends requests sequentially over HTTPS. Workers are distributed across all three entry points. Each request carries 1,024 one-row operations with separate IDs and outcomes sharing a replication round. The six shards have three voters each. The default harness runs the clients and voters on one host over loopback TLS with synchronous storage.

The loopback tests use a 40 ms Raft tick and a 2.5 second request timeout. With the checkout containing the [reports](../benchmarks/v0.1.0-preview.1/README.md), add `--server-defaults` to either workload to keep the generated node settings of 100 ms and 10 seconds. The VM test used the generated settings.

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

## Verify the published results

Run `task bench:verify` in a checkout containing the reports with the verified release in `.dev/download`. It recomputes throughput and expected recovery digests from the recorded work. To repeat the [rolling failure test](../benchmarks/restarts.py) with the Python wheel, run `task bench:restarts`. It starts its own three peers and interrupts the servers six times while clients write and resume their subscriptions.

## Read the results

The signed [release manifest](./install.md) covers `traffic.json` from GitLab CI. That short recovery test uses six workers, three shards and 128 independent inserts per request. The publisher verifies its binary digest, all three voter counts and the restored rows before signing. Use the longer commands above for load testing on your own hardware.

- `requests` counts completed HTTPS requests. `commits` counts acknowledged transactions. `acknowledged_rows` counts the affected rows.
- `seconds` includes the time to drain work that started before the deadline. Latency percentiles measure entire requests. A pipelined operation waits for that request's result.
- Before shutdown, the harness reconciles transaction and row counts on every voter. It then sends SIGKILL, restarts all three processes and compares per-shard row counts, logical revisions and SHA-256 values against contents computed independently from the client's write sequence.
- JSON is written only after recovery checks succeed. `sha256` identifies the executable. The timed section excludes bootstrap and recovery. Use a filesystem with real durable storage. Record CPU, disk, memory, cache conditions and competing workloads.

## Scope of a result

A local benchmark cannot predict write latency over a geographic quorum. A depth of 1,024 is suitable for throughput testing when many independent writes are available. A single synchronous application request has a different cost. The benchmark does not include cross-cloud networking, production data shapes, a subscriber fanout load or an equivalent SpacetimeDB run. Test those separately. The [harness](../tests/benchmark.py) and [load generator](../crates/atoll/src/bin/atoll/bench.rs) describe the exact workload.
