# Security boundaries

Run Atoll on a private network with disposable data. The preview assumes trusted hosts, administrators, clients within a granted role and non-malicious voters. Its consensus model handles crashes. A compromised operator or malicious voter is outside that model.

## Grant only the required access

Each peer has distinct generated credentials. Retrieve a single credential with `atoll --home ./cluster/node-2 credential ROLE` in a private terminal. Never send the whole client file to a consumer.

| Credential | Scope on this peer |
| --- | --- |
| `metrics` | Scrape `/metrics` |
| `reader` | Metrics, status, schema, placement, queries, scans and subscriptions |
| `writer` | Reader access, data mutations and supported SQL schema changes |
| `admin` | Writer access, checkpoints, checksums, backups and leadership transfers |
| `pg-reader` | PostgreSQL login `reader` |
| `pg-writer` | PostgreSQL login `atoll` |

The public Pages demo runs against synthetic data in the browser. Never enter real secrets there. The live console runs at the HTTPS origin of your peer. Console assets and health responses are available without a token from permitted networks. Data and management endpoints require authentication.

A placement rule applies to the **destination peer**. An authorized reader can read every row visible there. This is not per-user row-level security. Restrict client access to eligible networks, peer credentials and trusted application services. Do not let untrusted clients choose an arbitrary endpoint, routing field, SQL statement or table. A writer can create another unrestricted table or copy permitted data elsewhere. Protect downstream systems separately. Read [the full placement contract](./placement.md).

## Protect each copy

- Require verified TLS on clients. Use the exact host from the topology. Distribute the public CA to dedicated trust stores. PostgreSQL uses SCRAM and HTTPS uses scoped bearer tokens. Raft connections require mutual TLS and peer certificate pins.
- Protect `ca.key` offline. Restrict peer files to the service account. The example CA lasts 3,650 days and issued voter certificates last 365 days. Schedule [rollover](./operations.md) well before expiry. Manage credentials separately from TLS keys.
- Encrypt disks, snapshots, swap and backups at the infrastructure layer. The engine's data files and archives have no built-in encryption at rest. Avoid untrusted volumes and shared home directories.
- Limit public ingress and request rates outside the database. Prevent unapproved egress, including shared proxies that could hide a caller's network. Keep operator sessions and telemetry on approved networks. Peer metadata and placement rule values can be visible in configuration and schema inspection. Use opaque routing identifiers.
- Protect operator logs and external observability systems. Test error paths for sensitive information. Atoll omits record content, credentials and SQL text from its normal metrics and traces. A malicious client, debug tracing or an external proxy can still disclose data.
- Verify [signed downloads](./install.md) and pin the OCI digest. A valid signature identifies the signing key. It does not establish that a release is safe for a particular deployment.

## Before a production evaluation

This build lacks fine-grained grants, SSO, immutable audit storage, native at-rest key management, automated policy changes, online voter replacement, continuous point-in-time recovery and a production support guarantee. Resource limits are per component. Constrain the process and test adversarial and high-load conditions in an isolated environment. Validate failure behavior, residency and recovery on the actual infrastructure. No cloud compliance or independent audit is claimed.

The Atoll Rust crates forbid unsafe code. External dependencies and the static executable include native and unsafe implementations, including the TLS provider and allocator. Release evidence includes dependency inventories and scanner results. See [security reporting](../SECURITY.md) for private disclosure.
