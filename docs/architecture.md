# How peers agree

Applications can connect to any eligible peer for reads and writes. Atoll partitions a table by placement and optionally by shard. Each combination of eligible voters and shard number maps to a replication group. Groups elect leaders independently. One peer can lead a group and follow another.

## A write from Tokyo

1. Tokyo checks the connection, credentials, schema, primary key and [placement](./placement.md). If the row is excluded, the request fails before it enters the replicated log.
2. The local group proposes the operation. Raft forwards proposals to the current leader when necessary. Voting and replication stay within the group. Each direction uses authenticated TLS with provisioned peer identities.
3. The leader orders operations, and the group persists its log and Raft state on local disks. A majority must agree. Multiple operations can share a replication round.
4. Voters apply committed entries in log order. The state machine verifies placement and constraints again. The serving peer returns a receipt for the outcome. Applied changes enter a bounded history and go to live subscribers.

Every voter runs a single owner for its state machine. Requests and results move through channels. Each voter persists its state with redb. Checkpoints compact the log and retain the data, receipt window, revision and recent events. A lagging voter can catch up from a snapshot after compaction.

## Consistency and failure

A group read uses Raft ReadIndex and waits for local application of the committed prefix. Losing quorum stops authoritative service for that group. An isolated voter cannot accept local writes to merge later. Leader election and recovery take time. An interrupted request can have an unknown outcome. Use [request IDs](./protocol.md) for bounded retries.

A transaction belongs to one group. Within that group the full mutation is validated before the data changes. For a single plain SQL insert, voters check primary keys when the replicated entry applies. SQL-created tables also require the bound table definition to match. Concurrent inserts of distinct keys can both commit. If a key already exists, the whole insert fails with `23505`.

Transactions that read data, use conflict clauses or stage multiple changes use optimistic group revision checks. Two such transactions touching different rows in the same group can conflict. Retry the entire transaction on `40001`. Group revisions are independent and can have gaps.

Multi-group reads combine per-group results. They do not offer a cluster-wide atomic snapshot. A read touching an unavailable group can fail even when other groups are healthy. Use equality predicates on the placement and shard keys to narrow a scan. An excluded group is absent from this peer's results. This also affects joins, aggregates and counts.

## The default three-peer layout

| Data | Voters | Quorum |
| --- | --- | --- |
| Ordinary orders | Oregon, Frankfurt, Tokyo | 2 of 3 |
| Orders for `x` | Frankfurt, Tokyo | 2 of 2 |
| Each of three `kv` shards | Oregon, Frankfurt, Tokyo | 2 of 3 |

The first shard can share a group with ordinary orders and the SQL schema. Other shard leaders can run on other peers. The example is useful for seeing isolation and quorum loss. For a restricted group to tolerate one voter failure, choose at least three eligible voters.

## Reproduce a network interruption

Use a disposable Linux host and a checkout matching the verified server. From the project directory, run

```sh
ATOLL_BIN="$(command -v atoll)" python3 tests/links.py --one-way-ms 80
```

The [network test](../tests/links.py) starts three local processes. Bounded TCP relays pass encrypted bytes and delay each direction on the replication ports. The example adds a nominal 160 ms round trip. Client traffic stays local.

The test blocks incoming replication connections to one voter, checks that the other two can commit ordinary orders and verifies the restricted group's loss of quorum. It then disconnects all replication links. The peers must remain live and refuse stale reads. After reconnection the test checks recovery and retries the interrupted write with its original request ID. No external network settings change. Use this to inspect failure behavior. Actual cloud links also have bandwidth limits, jitter and packet loss.

## Capacity boundaries

These are preview limits. Plan for extra memory during scans, replication, checkpointing and backup. A serialized size is not a resident-memory budget.

| Resource | Limit |
| --- | --- |
| Voter layout | 1–63 peers and up to 128 groups in a specification. The example generator accepts 1–9 peers. |
| Shards | 1–64 per table |
| Group state | 640 MiB accounted key and row contents, 768 MiB snapshot |
| Key and field | 4 KiB encoded primary key, 1 MiB per field |
| Native write | 8 MiB, 65,536 rows |
| Pipeline | 2,048 independent operations within the same request limits |
| Scan | 65,536 rows and 64 MiB result |
| Receipt cache | 65,536 recent outcomes per group |
| Change history | Up to 4,096 events or 16 MiB per group, whichever fills first |

Live rows are in memory. Durable storage is required on each voter. Replacing that disk with empty storage can invalidate consensus safety. Keep voter IDs unique, prevent cloned processes from serving and follow the [recovery procedure](./operations.md). Dynamic membership, online repartitioning and automatic resharding are outside this preview. The [telemetry signals](./observability.md) can inform vertical scaling, admission control and client capacity.
