# Atoll v0.1.0-preview.1 on one host

Measured on 2026-12-25 UTC with the [public release](https://gitlab.com/digitalxero/atoll/-/releases/v0.1.0-preview.1) from commit [5fef13b2](https://gitlab.com/digitalxero/atoll/-/commit/5fef13b2af2fab1daf233523cc1584a43cf4adf0). These are independent runs made after publication. GitLab CI's shorter signed crash check is available as [traffic.json](https://gitlab.com/digitalxero/atoll/-/releases/v0.1.0-preview.1/downloads/traffic.json).

- Linux x86-64, Intel Core i7-12700H, 14 cores, 20 logical CPUs, 62 GiB RAM. The three servers and clients ran on the same shared host with Linux 6.9.3, a local NVMe drive and ext4. The page cache was left enabled between runs.
- Each shard had three voters. The harness used loopback HTTPS, mutually authenticated replication links and synchronous storage. Each request contained one or more separately acknowledged transactions. Each transaction wrote one row with a synthetic key and 16-byte text value.
- All numbers include the time to finish work already sent. Startup, recovery and final verification were outside the timed interval. Percentiles are in milliseconds per **whole request**. For `live` that includes waiting for and validating the stream events.
- Each run used a new cluster. All three processes were killed with `SIGKILL` and restarted. Every peer matched the expected row counts, revisions and logical SHA-256 digests computed from the input sequence. All eight runs together accounted for 52,666,834 acknowledged writes.

For distribution, browser and SQL checks, see [verification of the public packages](./validation.md).

## Completed loopback runs in execution order

| Report | Writes | Seconds | Writes/s | p50 ms | p95 ms | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [single](./single.json) | 19,066 | 10.010 | 1,905 | 9.02 | 14.14 | 17.37 |
| [insert](./insert.json) | 3,894,272 | 10.030 | 388,279 | 33.24 | 118.25 | 212.96 |
| [insert2](./insert2.json) | 3,894,272 | 10.025 | 388,474 | 31.73 | 118.24 | 249.64 |
| [single2](./single2.json) | 19,631 | 10.007 | 1,962 | 8.80 | 13.63 | 16.78 |
| [single3](./single3.json) | 19,113 | 10.005 | 1,910 | 9.02 | 14.00 | 17.18 |
| [insert3](./insert3.json) | 4,118,528 | 10.035 | 410,428 | 30.79 | 109.39 | 248.51 |
| [steady](./steady.json) | 37,223,424 | 60.024 | 620,139 | 27.50 | 38.78 | 89.24 |
| [live](./live.json) | 3,478,528 | 60.023 | 57,953 | 50.60 | 60.70 | 140.33 |

The three `single` and three `insert` runs used 18 workers, six shards and unique row keys. With one transaction per request the median was 1,910 writes/s. With 1,024 independent operations sharing a round of replication the median was 388,474 writes/s. The requests use different numbers of transactions, so their latencies should be interpreted alongside their respective depths.

`steady` used the same six shards and 18 workers. Each worker updated the same set of 1,024 keys repeatedly. `live` used three workers, three shards and nine filtered subscriptions. Each worker waited for every receipt and all three deliveries of each change before its next request. Clients verified 10,435,584 deliveries at 173,859 events/s, corresponding to 57,953 committed writes/s.

## An interrupted subscription run

Our first attempt at the one-minute `live` test stopped early with `57P03` (quorum unavailable or request expired). The client stopped on the first error without a retry. That attempt produced no rate or recovery report, so its outcome remains unknown. The table shows the completed repeat of the same workload. It should not be read as an availability measurement.

Between those attempts we ran two diagnostic trials. We sampled each peer's status about once per second. Each trial used the same executable, Rust crate, request depth, working set and nine subscriptions. Neither changed the storage or durability settings.

| Trial | Raft tick | Request timeout | Writes/s | Verified deliveries | Max round |
| --- | ---: | ---: | ---: | ---: | ---: |
| [Test settings](./live-observed.json) | 40 ms | 2.5 s | 46,801 | 8,429,568 | 1,077.195 ms |
| [Server defaults](./live-defaults.json) | 100 ms | 10 s | 54,239 | 9,805,824 | 481.132 ms |

The test settings apply to the loopback table above. In the first diagnostic trial, group 3 moved from leader 2 to 3 while the workload was running. With server defaults the active shards kept their original leaders in the status samples. Both runs verified all receipts and deliveries and passed the same forced-restart checks. We have no election log from the aborted attempt and cannot attribute it to either timing setting. Timing and background load can both affect results.

To use the server defaults with the checkout containing this report, pass `--server-defaults` to either `tests/benchmark.py` or `task bench:delivery -- --seconds 60 --depth 1024`. The standard commands do not sample status during the timed section. For a real application, handle [uncertain outcomes](../../docs/protocol.md), retry eligible writes with their original IDs and persist a stream cursor only after applying the change.

## Three virtual machines

A separate [three-guest run](./guests.json) installed the signed Debian package on three Debian 12 KVM guests. Each had two virtual CPUs, 1,536 MiB of RAM, a dedicated virtual disk, its own identity and one virtual interface on an isolated network for peer traffic. All guests shared the same physical CPU and NVMe device. No extra network delay was injected.

Each guest sent writes only through its local peer. Nine workers inserted 1,303,552 distinct rows in 10.098 seconds, or 129,094 writes/s. Elapsed time on the coordinating guest includes release of the start barrier, the three CLI invocations and receipt of all completion signals. Per-peer request p95 values are in the report. The workload used three shards, so its hardware, concurrency and replication links differ from the loopback runs.

To repeat on disposable machines, [provision the three peers](https://gitlab.com/digitalxero/atoll/-/blob/v0.1.0-preview.1/docs/operations.md) with private addresses and separate client networks. Keep the example table and shard definitions and start with an empty cluster. On each guest, set `ATOLL_HOME` to the local peer directory. Start this command on all three behind a shared barrier and measure wall time until the last client exits.

```sh
atoll bench --insert --workers 3 --batch 1 --pipeline 1024 --seconds 10 > client.json
```

After all clients exit, run `atoll checksums kv > before.json` on each guest. For the recovery test we disabled automatic service restarts, killed all three server processes, confirmed they were all down, started them and ran `atoll checksums kv` again. All rows, revisions and digests on every voter matched the independently generated data before and after restart. This test covers process crashes. The guests and physical host retained power.

## Continuous writes during failures

The [rolling restart run](./restarts.json) used the published Python wheel and the same server executable on one host. Five writers inserted 4,800 ordinary and 1,600 restricted orders while five subscribers checked delivery. We killed and restarted the current leader of the ordinary group three times, then each individual peer once. The writers kept their request IDs on 39 retries and the clients reconnected 209 times using their last applied cursors.

All 6,400 inserts survived a final simultaneous outage of the three server processes. Subscribers verified 17,600 deliveries, matching the authorized placements, request IDs, payloads and order within each group. The excluded peer had no restricted payload in its data or backups. These counts apply to this run within Atoll's bounded retry and replay windows.

To repeat this scenario with the [test harness](../restarts.py), use a verified download in `.dev/download`. From the checkout root run `task bench:restarts`. It creates its own temporary cluster and targets only its child processes. The report is written to `.dev/restarts.json`.

## Reproduce the loopback runs

Use the [performance guide](https://gitlab.com/digitalxero/atoll/-/blob/v0.1.0-preview.1/docs/performance.md) at the release commit and a fresh [verified download](https://gitlab.com/digitalxero/atoll/-/blob/v0.1.0-preview.1/docs/release.md). Set `ATOLL_BIN` to the verified executable. Run the two insert commands in the order above, keeping each result under a distinct filename. For `steady` run

```sh
python3 tests/benchmark.py --seconds 60 --workers 18 --shards 6 \
  --batch 1 --pipeline 1024 --out .dev/steady.json
```

For `live` run `task bench:delivery -- --seconds 60 --depth 1024`. That benchmark also uses the Rust client from the signed release. The reports identify the inputs by digest.

| Input | SHA-256 |
| --- | --- |
| Linux amd64 executable | `b54fe9a45b329c18ea0ebc3d6c2ab3a17d9b7823e3c0bc92f8902d5591e239cb` |
| Rust client archive | `6c2202b9cf52c1b780a8a70e9a7941d6915ebeaf47afff10e23407b17f7c97d9` |
| Python wheel | `2956f1e186d174bac315cb6018864d77bdb2c8f05e03dda2eda9c3426726911b` |

## Audit the reports

From a checkout containing this directory and a [verified release download](https://gitlab.com/digitalxero/atoll/-/blob/v0.1.0-preview.1/docs/release.md) under `.dev/download`, run

```sh
python3 benchmarks/verify.py
```

The [checker](../verify.py) matches the server and Rust client digests, recalculates transaction and event rates, and reconstructs each shard from the recorded per-bucket request counts. It uses the [benchmark's data generator](https://gitlab.com/digitalxero/atoll/-/blob/v0.1.0-preview.1/tests/benchmark.py) to check all eleven recorded sets of recovery digests. The JSON files are observations from local runs. Only the release downloads are covered by the signed manifest.

These measurements cover small synthetic values in memory with a local durable log. Inter-region latency, separate physical storage devices, larger values, SQL workloads and other database engines were outside this comparison.
