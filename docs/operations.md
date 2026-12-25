# Operate a cluster

This is a developer preview. Practice the full recovery procedure on disposable data before depending on an installation. Start with [the local cluster](./quickstart.md).

## Put voters on separate hosts

Use private, authenticated administration channels. Give each voter durable local storage. Synchronize clocks for certificate validation. Plan the [row and ingress policies](./placement.md) together.

```sh
umask 077
atoll example --peers 3 > topology.toml
# Edit the file, then bootstrap once from an isolated provisioning machine.
atoll init --spec topology.toml --dir ./cluster --bind 0.0.0.0
```

1. Before bootstrap, set unique IDs, location labels, private hosts, ports and permitted client networks. Use DNS names or IPs that both the other voters and authorized clients can resolve. The provisioner issues certificates for these hosts.
2. Permit the Raft ports only between the designated voters. Permit PostgreSQL and HTTPS only from approved client and operator ranges. The bind address above is for hosts protected by those controls.
3. Send **only** the matching `node-N` directory to each host, preserving the private files, ownership and modes. Do not send the parent directory or CA key. Do not deploy duplicate copies of a voting identity. Move the client credentials into your secret store. The CLI requires the local `client.toml` for online commands. The server can operate without it.
4. On each host run `atoll --home /var/lib/atoll/node-N serve` as the unprivileged data owner. Use the actual numeric ID. Never initialize the hosts separately.
5. Verify `status` and the voter set of each group on every peer. Verify representative authorized and denied queries and subscriptions before admitting traffic. Retain the topology and offline recovery credentials securely.

For the packaged service create a systemd override with `sudo systemctl edit atoll`. For node 2 the override is

```ini
[Service]
ExecStart=
ExecStart=/usr/bin/atoll --home /var/lib/atoll/node-2 serve
```

Use `sudo systemctl enable --now atoll` after provisioning. The default `run` command is only for a single peer. To run a provisioned member in a container, mount its directory read/write at `/var/lib/atoll/node-2` for UID 10001 and pass `--home /var/lib/atoll/node-2 serve` after the verified image reference.

## Monitor availability

```sh
export ATOLL_HOME="$PWD/cluster/node-2"
atoll status
atoll tables
atoll checksums orders
```

Readiness requires local groups to be serviceable. Liveness is independent of quorum. Inspect each group's leader and applied index. Preserve a majority in every affected group during maintenance. A two-voter group will be unavailable while either voter is stopped. The default tick is 100 ms, heartbeat is two ticks and base election timeout is twelve ticks. The default group request timeout is 10 seconds. Test inter-region latency and outages before setting client deadlines.

In Reef, open **Recovery** and choose **Calculate checksums**. Copy the report to a trusted operator session on another eligible peer and paste it into **Comparison report**. The comparison runs locally in that browser. Different revisions are shown separately from mismatched contents.

Compare `checksums` between eligible peers at the **same group revision**. A concurrent writer can invalidate a comparison. The digest covers canonical rows sorted by encoded primary key. Use `--group N` to limit the work. Checksumming a large group can delay other operations. [Configure metrics and traces](./observability.md) to watch latency, capacity, quorum and replication lag.

## Maintenance and failover

- On the current leader, `atoll transfer --group 1 --to 3` requests a transfer to voter 3. Verify the new leader in status before continuing. Success acknowledges the request.
- `atoll checkpoint` compacts local logs. Preserve free disk and memory for checkpoints and incoming snapshots. A checkpoint on a voter is part of its live state.
- Before an upgrade, take a verified backup and check format and protocol compatibility. Stop one voter using SIGTERM. Wait for shutdown. Replace the executable, restart on its existing home and verify catch-up before continuing. Cross-version compatibility is not guaranteed in previews.
- After a crash, restart with the original identity and disk. If a disk is missing or corrupt, fence off the affected peer. Do not reset the directory, reinitialize that voter or reuse an old disk image alongside live voters. Use a fresh-cluster restore when the original state cannot be recovered safely.

## Take a backup

The example's Frankfurt voter hosts every group. Quiesce writes for a consistent cut across groups. Run these commands as a trusted operator on that peer.

```sh
export ATOLL_HOME="$PWD/cluster/node-2"
atoll checksums orders > orders.before.json
backup_id=$(atoll backup | jq -er .backup)
archive="$ATOLL_HOME/backups/$backup_id"
test -s "$archive/manifest.json"
```

A backup captures each local group independently. Use repeated `--group N` arguments when splitting a backup across eligible peers. Record exactly one copy of each group for the restoration plan. Store each `group-N.atoll` file in an approved location. Backups can include sensitive history. Encrypt them and authenticate the manifests independently. An archive hash only detects corruption if the manifest is trusted.

## Recover into a new cluster

With the example cluster stopped, keep `archive` set to the directory above. In this local example the provisioning host is trusted for **every** group.

```sh
atoll init --dir ./restored --spec ./cluster/topology.toml \
  --restore-manifest "$archive/manifest.json"
for n in 1 2 3; do
  atoll --home "./restored/node-$n" restore --from "$archive"
done
```

- For multiple manifests, repeat `--restore-manifest` at initialization and `--from` as needed when staging. Preserve IDs, labels, networks, schemas and placement. Hosts and ports may change. Manifests must all come from the same source cluster and cover every group exactly once.
- Each fresh peer stages only its approved files. In a distributed recovery send only those files to that location. Never mount a bundle of forbidden groups there. Missing or mismatched archives prevent startup.
- Start all prepared peers with `serve`. Compare row counts and SHA-256 values with the pre-backup records. Verify routes, schema and login restrictions. The new cluster has fresh identities, credentials, receipts, cursors and revisions. Rebuild client caches before switching traffic. Do not replay unresolved writes blindly.

## Replace a peer's credentials

Stop the selected peer and run `atoll --home ./cluster/node-2 rotate-credentials` as its owner. Store and distribute the six new secrets using a private channel. Restart, check a new login with each role and confirm the old credentials are rejected. Other peers keep their credentials. For an interrupted installation, run `rotate-credentials --resume` on the same stopped peer before restarting.

## Replace the CA and peer certificates

Use a trusted provisioning host with the current peer configuration. Generate a new set once with `atoll --home ./cluster/node-1 tls issue --dir ./identities`. Protect `identities/ca.key` offline. Give applications the combined `identities/trust.pem` before activation. Deliver only the matching `identities/node-N` bundle to each voter.

Complete one row of this table **across the entire cluster** before starting the next. Stop, update, restart and check one peer at a time. These commands illustrate peer 2.

| Offline command | Required `tls_phase` after restart |
| --- | --- |
| `atoll --home ./cluster/node-2 tls prepare --bundle ./identities/node-2` | `prepared` |
| `atoll --home ./cluster/node-2 tls activate --bundle ./identities/node-2` | `activated` |
| `atoll --home ./cluster/node-2 tls finalize --bundle ./identities/node-2` | `steady` |

Once all peers are activated, switch applications to `identities/ca.pem`. Verify old-root-only clients fail and new clients work. If the offline installation is interrupted, use `atoll --home ./cluster/node-2 tls resume` with the peer stopped. A planned rollover temporarily accepts both generations. Treat compromise of an existing voting key as a separate incident requiring containment.

## Administrative requests

The CLI uses authenticated HTTPS for online operations. Corresponding admin-only POST endpoints accept `/v1/admin/backup` with `{"groups":[1]}`, `/v1/admin/checksums` with `{"table":"orders"}`, `/v1/admin/checkpoint` with an empty body and `/v1/admin/transfer` with `{"group":1,"to":3}`. Backup and checksums default to all applicable local groups when `groups` is omitted. Restore, credential replacement and voter identity changes require offline access.
