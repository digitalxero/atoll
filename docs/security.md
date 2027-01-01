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

## Website analytics

The public website and its guides use the shared Digitalxero [GoatCounter](https://digitalxero.goatcounter.com/) account for cookieless pageviews, campaign labels and repository, docs, demo and Discord link clicks. Analytics can be disabled by clearing the account code as described below. The database, embedded Reef console and interactive console demo contain no analytics. Website navigation and local assets continue to work when analytics is blocked or offline.

The first-party script uses no cookies, visitor identifiers, fingerprinting APIs or persistent visitor storage. It honors Do Not Track and Global Privacy Control and sends only from `https://atoll.digitalxero.dev`. Preview hosts, local development, file URLs and framed pages send nothing. There is no consent banner. The page keeps its outgoing `no-referrer` policy. Only an incoming HTTP(S) referrer's **origin** is sent explicitly, so Hacker News, Reddit and Lobsters can be measured without their paths, query strings or fragments. GoatCounter still receives the network information inherent to an HTTPS request, including IP address and browser headers; see its [privacy policy](https://www.goatcounter.com/privacy).

Only these campaign parameters are accepted: `utm_source`, `utm_medium`, `utm_campaign`, `utm_term`, `utm_content` and `ref`. Values must be 1–64 ASCII letters, digits, underscores or hyphens, starting with a letter or digit. Duplicate parameters, URLs, email addresses, free text and oversized values are dropped. Use public, non-personal campaign labels: never put names, addresses, credentials or other sensitive data in campaign links. Other query parameters and URL fragments are never sent. Page paths come from the static build, not visitor input. Click destinations and link text are not sent.

GoatCounter's [campaign widget](https://www.goatcounter.com/help/campaigns) groups by `utm_campaign` and uses `utm_source` or `ref` as the source. To make all five UTM fields and `ref` visible, each accepted parameter also produces one event on the landing page, for example `atoll-utm-medium-email` or `atoll-ref-partner`. Find these in the dashboard's Events view. Events have no leading slash. Pageviews use `/atoll/` and `/atoll/docs/<guide>.html` so a shared account can distinguish the four product sites.

Newsletters often provide no referrer. Use links such as `https://atoll.digitalxero.dev/?utm_source=newsletter&utm_campaign=launch`, optionally adding the other UTM fields. Campaign events describe the landing URL; the script does not save or propagate attribution across pages.

### Maintainer setup

The shared account's public code, `"digitalxero"`, is configured in `web/site/analytics.json`. Set `accountCode` to `""` in that one file to disable analytics, or restore `"digitalxero"` to enable it again. No API token is needed. Use the same account code for all four Digitalxero product websites rather than creating separate site endpoints.

Run `npm --prefix web run site` through the usual reviewed site workflow. The build generates the endpoint `https://<accountCode>.goatcounter.com/count`, adds a first-party external script and footer privacy note to every public page and guide, and permits only that exact endpoint in `connect-src`. `script-src 'self'`, `img-src 'self'` and the demo CSP stay unchanged. An empty code removes the script, notice and CSP allowance again. Invalid codes fail the build before replacing its output. This configuration change does not itself deploy anything; keep the existing protected Pages publishing process.

Link categories are detected with one delegated handler, including future dynamically inserted anchors and middle clicks. To label an external docs/demo destination with an unusual URL, use `data-analytics="docs"` or `data-analytics="demo"` on its anchor. Other supported overrides are `repo-gitlab`, `repo-github` and `discord`; an empty or unknown override opts the link out. The resulting event is `atoll-click-<category>`. No Discord URL is added by this integration.
