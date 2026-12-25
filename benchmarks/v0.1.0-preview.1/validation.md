# Checks on the published preview

On 2026-12-25 UTC we downloaded [v0.1.0-preview.1](https://gitlab.com/digitalxero/atoll/-/releases/v0.1.0-preview.1) without GitLab credentials and checked it against [commit 5fef13b2](https://gitlab.com/digitalxero/atoll/-/commit/5fef13b2af2fab1daf233523cc1584a43cf4adf0). These checks ran after the [release pipeline](https://gitlab.com/digitalxero/atoll/-/pipelines/3246589044). They cover a developer preview with synthetic data on one physical Linux host.

## What shipped

- The release and nested Go tags both point to the tested commit. Both source archives matched all 241 Git paths, file contents and executable bits.
- All 22 release links and 13 APT/DNF repository files were publicly readable. We checked the signed release manifest, both package signatures, both signed repository indexes and the Cosign image signature against the pinned keys. Removing the signatures from disposable package copies reproduced the packages tested before signing.
- The server in the archive, installed packages and running Docker container had the same SHA-256 digest. The image registry exposed an explicit preview tag and no `latest` or `stable` alias.

| Item | SHA-256 |
| --- | --- |
| Linux amd64 executable | `b54fe9a45b329c18ea0ebc3d6c2ab3a17d9b7823e3c0bc92f8902d5591e239cb` |
| OCI manifest | `c16d156df44f20553d42e534a498f589a79953a90b6377a0b2dcd96fcc9dd129` |

Use the [installation guide](../../docs/install.md) to establish trust before running the server. The [verification task](../../docs/release.md#check-public-downloads) downloads the entire release, checks the signed artifacts and extracts the server.

## What we exercised

| Surface | Observed result |
| --- | --- |
| APT and DNF | Debian 12, Debian 13, Ubuntu 24.04 and Rocky Linux 9 installed by package name from the public repositories. We wrote, restarted, read, backed up and removed each package. The service account and database survived removal. Minimal images need the OS CA bundle for HTTPS. |
| Packaged service | Both package formats ran under systemd with the `atoll` account. Three Debian VMs used separate identities and virtual disks, rejected remote clients outside their permitted networks, served local TLS clients and recovered after restarts. |
| Containers | Docker Engine 20.10.24 pulled the public image by digest in a Debian VM. UID 10001, a read-only root, no Linux capabilities and a named volume worked across recreation. Three rootless Podman containers tested replication, ingress rules and recovery. |
| Client packages | Fresh consumers used the Python wheel, npm tarball, Go archive and Rust crate. The four [guide examples](../../docs/clients.md) received both a snapshot and a live update across three peers. A separate Go module resolved through `proxy.golang.org` and the Rust Git dependency resolved at the release commit. |
| PostgreSQL clients | pgbench 17, 18 and 19 ran a custom insert and lookup using simple, extended and prepared queries on all three peers. We covered a topology table and a SQL-created table. All 4,320 distinct inserts were visible through the native API on every peer. This was a compatibility check. See [SQL and protocol coverage](../../docs/compatibility.md) for the limits. |
| Row placement | Six SQL writers made 576 attempts against 96 restricted primary keys. One insert committed per key. Every other attempt returned `23505`. The excluded peer rejected writes to existing and unused keys. SQL, COPY, native reads, local files, backups and logs were checked before and after a forced restart. |
| Partitions | With 80 ms of added delay per direction between local peers, a majority kept writing ordinary orders. A two-voter restricted group stopped accepting writes when it lost one voter. A total partition refused quorum reads. Reconnection restored service and preserved retry receipts. |
| Reef | Chromium, Firefox and WebKit exercised the public site and demo as well as the authenticated console on a running cluster. Each engine ran 20 automated accessibility audits on the site and 11 in the live console. |

## Repeat the failure tests

With the verified release under `.dev/download` and the [development dependencies](../../docs/release.md#develop-locally) installed, run these commands from the checkout containing this report. Each test creates a disposable local cluster.

```sh
export ATOLL_BIN="$PWD/.dev/download/candidate/atoll"
.dev/qa/bin/python3 tests/sql_inserts.py
python3 tests/links.py --one-way-ms 80
python3 benchmarks/restarts.py
```

[Measured throughput and recovery](./README.md) includes the raw reports. These checks used network isolation, injected latency and process crashes. A multi-cloud deployment still needs its own network, resource, availability and restore tests.
