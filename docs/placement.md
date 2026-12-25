# Choose where a row can live

Start with a complete topology. Place a rule under the table it protects. In the example, `orders` has the composite primary key `(customer_id, id)`. All writes for one customer and order number resolve to exactly one group.

```toml
[[tables.exclude]]
field = "customer_id"
equals = "x"
providers = ["aws"]
regions = []
peers = []
```

This rule removes every AWS peer from the voter set for matching rows. A peer outside the set has no local log or snapshot for that group. Its SQL queries, scans, subscriptions, backups and checksum requests cannot return that group's rows. An attempt to write the row there fails before log submission.

## Define a topology

```sh
atoll example --peers 3 > topology.toml
```

Edit the generated file before running `atoll init --spec topology.toml --dir ./cluster`. The three locations are operator-assigned labels. Replace the loopback addresses with routable private DNS names or IPs for a distributed deployment. See [operations](./operations.md) for binding and deployment.

- Use exact canonical values for `equals`. Comparisons are case-sensitive. Use numeric peer IDs, regions or provider labels present in the same topology.
- The field must be a non-null primary-key column. The primary key is immutable. An account can reuse an order number belonging to another account. There is no separate global uniqueness constraint on `id`.
- Within a rule, matching providers, regions and peers are all excluded. When multiple rules match the row, their exclusions accumulate. Initialization rejects an unknown target or a possible combination that leaves zero eligible peers.
- A table can have 1–64 shards. For multiple shards, `shard_by` must also belong to the primary key. More shards spread leadership and create more independent transaction boundaries.
- SQL-created tables use the default all-peer group. Declare protected tables in the topology. Put related tables under matching rules and shard keys if they must commit together.

## Choose enough voters

The default ordinary group has three voters. Any two can commit. The restricted group in the example has two voters. **Both must be reachable.** Losing Frankfurt or Tokyo stops that group's quorum reads and writes. Ordinary rows remain available if two of the original three peers can communicate.

For one-failure tolerance on protected orders, start with at least three eligible voters outside AWS. The number of voters matters more than the number of regions named in the configuration. A single eligible voter has one copy.

The [six-peer test](../tests/residency.py) combines a provider exclusion for one customer, a region exclusion for one order number and a peer exclusion for another customer. It races inserts for each key, kills the leader of the three-voter subset, retries an update on the survivors and inspects query results, streams, data files and backups after restart. To run it against a verified local binary, install psql and run `ATOLL_BIN="$(command -v atoll)" python3 tests/residency.py` in the source checkout.

## Protect the client boundary

With any placement exclusions, the default client policy is loopback only. For remote clients, configure `client_networks` on every peer. The following entries replace the corresponding fields in the generated peer blocks.

```toml
# Oregon's [[peers]] block
client_networks = ["10.20.0.0/24"]
# Frankfurt's separate [[peers]] block
# client_networks = ["10.30.0.0/24"]
# Tokyo's separate [[peers]] block
# client_networks = ["10.40.0.0/24"]
```

Networks on peers with different visibility must be disjoint. Atoll checks the TCP source address for both HTTPS and PostgreSQL. Forwarded headers have no authority. Include the necessary local administration sources in your access plan. With explicit networks, even loopback needs a matching entry.

Configure private routing and firewalls to prevent clients in an excluded network reaching a more permissive endpoint through NAT, VPNs or a shared proxy. Distribute only the credentials for the peers available to that application. The database cannot infer a caller's physical cloud through a proxy. Protect clients, caches, exports and backups separately.

## Check a destination before sending a payload

Send only the fields needed to route the row to `POST /v1/placement` on the intended endpoint. Use the peer CA and a reader token.

```json
{"table":"orders","values":{"customer_id":"x"}}
```

The reply includes the group, voter IDs and `local`. A false value means that endpoint cannot serve the row. For sensitive keys, compute the eligible destination on the trusted side before making even this request.

## Keep the rule intact

Use the same key when retrying a mutation. The state machine rechecks the placement before applying a committed write and validates rows and history during snapshot installation. The same schema and placement are required on restore. A mixed-group transaction fails as a unit.

This preview supports static layouts. Editing provisioned topology files cannot move existing data. For a rule change, prepare a separate approved environment and a reviewed data migration with a cutover, verification and a retention plan for all old copies. The preview does not automate that process or enforce a policy across unrelated tables.
