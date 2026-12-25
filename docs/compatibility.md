# Connect a PostgreSQL client

Atoll speaks a subset of the [PostgreSQL frontend/backend protocol](https://www.postgresql.org/docs/current/protocol-flow.html) over TLS. It has its own SQL executor, storage format and replication protocol. Full PostgreSQL compatibility remains a target. Test your application's queries, migrations and client startup sequence on disposable data.

## Open a verified connection

Using Frankfurt from the [three-peer example](./quickstart.md), run

```sh
export ATOLL_HOME="$PWD/cluster/node-2"
export PGHOST=127.0.0.1 PGPORT=7532 PGDATABASE=atoll PGUSER=atoll
export PGSSLMODE=verify-full PGSSLROOTCERT="$ATOLL_HOME/ca.pem"
PGPASSWORD="$(atoll credential pg-writer)" psql -X
```

For read-only access use `PGUSER=reader` and `atoll credential pg-reader`. Store credentials in a private secret store or a properly protected password file. The server requires UTF-8 and uses UTC.

```sql
CREATE TABLE shipments (
  id bigint PRIMARY KEY,
  label text NOT NULL,
  sent boolean DEFAULT false
);
BEGIN;
INSERT INTO shipments (id, label) VALUES (1, 'Frankfurt');
UPDATE shipments SET sent = true WHERE id = 1 RETURNING id, label;
COMMIT;
SELECT id, label FROM shipments WHERE sent ORDER BY id;
```

SQL-created tables use the unrestricted group. To keep rows off specific clouds, [declare their schema and placement](./placement.md) at bootstrap. Every node enforces eligibility on the PostgreSQL path as well as HTTPS.

## Wire behavior

| Area | Preview support |
| --- | --- |
| Connection | Protocol 3.0 and 3.2, direct TLS and SSLRequest, SCRAM-SHA-256 and channel binding, startup parameters, backend keys and cancellation |
| Simple query | Single and multiple statements, transaction status, command tags and SQLSTATE errors |
| Extended query | Parse, Bind, Describe, Execute, Close, Flush and Sync. Named statements, text and binary parameters and results, suspended portals and pipelining |
| Function calls | [FunctionCall and FunctionCallResponse](https://www.postgresql.org/docs/current/protocol-message-formats.html) for [selected scalar functions](../crates/atoll/src/postgres/fastpath.rs), including integer arithmetic, strings and session information. Unknown OIDs return `42883`. |
| Bulk data | `COPY FROM STDIN` and `COPY TO STDOUT` in text, CSV and binary formats within request limits |
| Notifications | `LISTEN`, `UNLISTEN` and `NOTIFY` on one peer. Delivery follows commit. Use [native subscriptions](./clients.md) for replicated data changes and replay. |
| Discovery | Selected `pg_catalog` and information schema views, driver metadata, psql `\dt+`, `\di+`, `\d+ orders`, `\dp orders`, `\dn+`, `\l+` and `\du+` |

The compatibility version reported at startup is `16.0 (Atoll …)`. It is a client compatibility hint. There is no PostgreSQL WAL interface, replication slot, physical backup protocol, extension loader or unrestricted access to PostgreSQL system functions. Large objects and arbitrary server settings are outside preview coverage.

## Read the catalogs

The preview has two independent PostgreSQL roles. The role membership catalog is empty. The role and placement checks apply even when `\dp` shows no PostgreSQL grants. `pg_settings` and `current_setting` expose supported session parameters.

Atoll shards are internal to a table. They do not appear as PostgreSQL partitions, so `pg_partition_ancestors` returns an empty set for an Atoll relation. The executor supports one set-returning function per select list, including bounded integer `generate_series` and one-dimensional `unnest`. Array subscripts start at one. An empty array has cardinality zero and a null `array_length`.

Size functions report **logical bytes on this peer**. `pg_table_size` counts committed rows with encoding overhead, `pg_indexes_size` counts encoded primary keys, and `pg_total_relation_size` adds the two. `pg_database_size` totals the hosted groups. These functions scan local data with quorum reads. They omit logs, spare pages and checkpoints. Shared Raft files prevent a per-table disk allocation figure. Use filesystem metrics for disk provisioning.

## SQL surface

- Create and drop tables with an explicit primary key, constant defaults and nullability constraints. The primary key is the only uniqueness constraint. Protected topology tables have fixed schemas.
- Insert values, update, delete, use supported primary-key conflict actions and return affected rows with `RETURNING`.
- One plain insert can commit alongside other inserts on different keys in simple, extended and prepared execution. Duplicate keys reject the whole statement. A read, conflict clause or additional mutation in the transaction retains the optimistic revision check.
- Select with predicates, order, limit, offset, aggregation, grouping, supported subqueries, derived tables, set operations and inner, cross or left joins. Supported window functions include `row_number`, `rank` and `dense_rank`.
- Begin, commit, roll back and use savepoints. A write transaction must observe and mutate a single placement group and shard. A group revision change can fail an optimistic transaction with `40001`. Retry the **entire** transaction after rereading inputs.
- Text, boolean, smallint, integer, bigint, real, double precision, numeric, UUID, JSONB, bytea, date, timestamp, timestamptz, text arrays and smallint arrays are supported with bounded representations. Numeric precision, collations, time zones and type coercion can differ from PostgreSQL.

No general `ALTER TABLE`, foreign keys, secondary indexes, sequences, stored procedures, row locks or general recursive queries are available. Queries over several groups can observe different points in time. Cross-group writes fail. Avoid relying on PostgreSQL isolation levels or planner behavior.

## Driver checks

The [integration suite](../tests/e2e.py) runs real peers. It covers psql, psycopg, asyncpg, tokio-postgres, Go pgx, node-postgres and pgJDBC. The exercised paths include TLS verification and bad credentials, binary values, COPY round trips, savepoints, cancellation, cursor fetches and metadata discovery. Each driver covers a different portion of the surface. These checks do not certify an ORM, a migration framework or a complete PostgreSQL conformance suite.

The preview's catalog checks ran locally with psql 15.20, 16.16, 17.12, 18.7 and 19.0. The [driver tests](../tests/drivers.py) also issue the newer clients' constraint lookup on older CI clients.

On the [published preview](../benchmarks/v0.1.0-preview.1/validation.md), six SQL writers competed for the same 96 restricted order keys through the two eligible peers. Each key had one winner. The excluded peer returned no restricted rows through SQL or COPY before or after a forced restart.
