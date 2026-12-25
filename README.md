# Atoll

[Website and console demo](https://digitalxero.gitlab.io/atoll/) · [Try three peers](./docs/quickstart.md) · [Install](./docs/install.md) · [Downloads](https://gitlab.com/digitalxero/atoll/-/releases)

Atoll is a Rust database with active read/write peers, placement rules for individual rows and live subscriptions. Put peers in different regions, providers or data centers. An application can write through any eligible peer. Each group of eligible voters orders its own writes with Raft.

**Developer preview · v0.1.0-preview.1.** Use disposable data. Membership and placement are fixed at bootstrap. Transactions commit within a single placement group and shard. PostgreSQL compatibility is partial. The preview has bounded in-memory state and durable local disks.

## Run one peer

From the checkout, with Rust 1.93.1, a C toolchain and CMake installed, run

```sh
cargo build --locked --release --bin atoll
./target/release/atoll run --dir ./data
```

In another terminal, write a row and read it back.

```sh
export PATH="$PWD/target/release:$PATH"
export ATOLL_HOME="$PWD/data/node-1"
atoll write orders '{"customer_id":"demo","id":"1","status":"paid"}'
atoll sql "SELECT id, status FROM orders WHERE customer_id='demo'"
atoll watch orders --snapshot
```

Connect to the embedded Reef console at `https://127.0.0.1:7443/` after trusting `data/node-1/ca.pem` in a dedicated browser profile. Run `atoll credential reader` in a private terminal for read-only access. Keep the generated key material and tokens private.

## Try the placement rule

The [three-peer example](./docs/quickstart.md) places orders for `customer_id = 'x'` in Frankfurt and Tokyo. The Oregon peer has no voter, log, snapshot, readable row or changefeed entry for that placement. Both eligible peers are needed for quorum. The location names in a local run are labels.

- [Define placement and network boundaries](./docs/placement.md)
- [Subscribe from TypeScript, Go, Python or Rust](./docs/clients.md)
- [Use the native HTTPS and streaming APIs](./docs/protocol.md)
- [Connect PostgreSQL drivers and check SQL coverage](./docs/compatibility.md)
- [Understand replication and consistency](./docs/architecture.md)
- [Rotate keys, transfer leadership and restore backups](./docs/operations.md)
- [Export metrics and traces](./docs/observability.md)
- [Review throughput and latency or repeat the benchmarks](./docs/performance.md)
- [See how the public preview was verified](./benchmarks/v0.1.0-preview.1/validation.md)
- [Review trust boundaries and preview limits](./docs/security.md)

## Work on Atoll

Use `task --list` to see the development commands. `task test` checks the Rust workspace. `task check` also runs real peers, SDKs, PostgreSQL drivers and browser checks after [setting up the tools](./docs/release.md).

Rust code maintained here forbids `unsafe_code`. The dependency graph includes native code in components such as the TLS provider and static Linux allocator. Atoll is [MIT licensed](./LICENSE). See the [Reef brand guide](./design/BRAND.md), [original design study](./prototype/README.md) and [release process](./docs/release.md).
