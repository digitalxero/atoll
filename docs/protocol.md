# Native HTTPS and change streams

Use HTTPS for JSON requests and Server-Sent Events (SSE) for live changes. Each client connects to one peer. Verify the peer hostname against the issued CA. Put the token in the `Authorization: Bearer` header. Never put a token in a URL.

## Try a request

With [the example cluster](./quickstart.md) running, use Bash and curl. The helper reads the header through a pipe to keep it out of the process arguments. Avoid shell tracing.

```sh
export ATOLL_HOME="$PWD/cluster/node-2"
origin=https://127.0.0.1:7543
api() {
  printf 'Authorization: Bearer %s\n' "$(atoll credential writer)" |
    curl --silent --show-error --fail-with-body \
      --cacert "$ATOLL_HOME/ca.pem" --header @- "$origin$1" "${@:2}"
}
api /v1/status
api /v1/scan --json '{"table":"orders","filter":{"customer_id":"x"},"limit":50}'
api /v1/sql --json '{"sql":"SELECT id FROM orders WHERE customer_id=$1","params":["x"]}'
```

`GET /v1/tables` lists schemas. `POST /v1/placement` returns routing details for a table and key. Use the [placement guide](./placement.md) before sending restricted data. The SQL endpoint accepts one statement per request. Use the [PostgreSQL endpoint](./compatibility.md) for stateful sessions.

## Commit a write

```sh
api /v1/write --json '{
  "table":"orders", "mode":"upsert",
  "request_id":"b8596c6c-c899-47dc-a169-c0213fb3a1da",
  "rows":[{"customer_id":"x","id":"20","total":"10.50","status":"paid"}]
}'
```

A receipt contains `id`, `group`, `index` and `affected`. The index is the logical data revision in this group. A single replicated log entry can contain many independent revisions.

- `insert` rejects duplicate keys. `upsert` replaces the row or creates one. `update` only replaces existing rows. For a partial edit use a SQL `UPDATE`. Missing native fields take their defaults or nulls.
- `delete` accepts the primary key. Updates and deletes for absent keys affect zero rows.
- Use JSON strings for bigint and numeric values. This avoids rounding on clients that decode all numbers as doubles. JSONB and arrays use native JSON. SQL nulls use `null`.
- Set `request_id` before sending. Retry an uncertain outcome with the same UUID and unchanged body in the same group. Within the last 65,536 recorded outcomes per group, a replay returns the stored result and a different operation with that UUID fails. Older requests may execute again. An omitted ID is assigned by the server.
- For optimistic writes, use `expect` with the group's revision from a scan. Other writes to the same group can invalidate it. After a conflict, reread, recompute and use a fresh ID.

## Atomic batches and independent writes

Use `POST /v1/transaction` when all batches must commit or fail together. One receipt covers the entire transaction.

```json
{
  "request_id": "45545cb6-a8b9-468a-b0d3-79a549b2e836",
  "batches": [
    {"table":"orders","mode":"upsert","rows":[{"customer_id":"x","id":"21","status":"open"}]},
    {"table":"orders","mode":"delete","rows":[{"customer_id":"x","id":"20"}]}
  ]
}
```

Use `POST /v1/pipeline` to share a quorum round across up to 2,048 ordered, **independent** writes. Every operation gets a separate result. Inspect every entry in `results` even after HTTP 200. A duplicate key in the first operation can coexist with a successful second operation. The server checks routing and input validity for the entire request before submitting it.

```json
{
  "writes": [
    {"table":"orders","mode":"insert","request_id":"1f326bc0-548e-40ba-8511-c8547bded84e","rows":[{"customer_id":"x","id":"21"}]},
    {"table":"orders","mode":"insert","request_id":"6ac73854-1fca-443b-b2ee-e68785105c43","rows":[{"customer_id":"x","id":"22"}]}
  ]
}
```

All rows in one request must share a placement group and shard. The preview accepts at most 8 MiB per request or encoded command, 65,536 rows and 1,024 batches per atomic transaction. Large writes should use smaller requests with explicit IDs.

## Follow a table

```sh
api '/v1/changes/orders?snapshot=true' --no-buffer
```

The stream includes only groups visible at this peer. Each SSE `data` field is a JSON object. The server sends periodic keep-alives. Consumers should handle four event types.

| Kind | Action |
| --- | --- |
| `snapshot` | Stage rows from this group. Each event contains up to 128 rows. |
| `ready` | Finish snapshot or replay, then save the supplied cursor. |
| `change` | Apply the ordered batches in `changes`, then persist the cursor. Use the full key for deletes. |
| `reset` | Stop consuming and build a new snapshot. |

For a subscription to one customer, supply an equality filter in the body of a POST. This keeps key values out of the URL.

```sh
api /v1/changes/orders --no-buffer --json '{"filter":{"customer_id":"x"},"snapshot":true}'
```

Filters can combine any non-null primary key fields. Each event contains only matching rows, even for a mixed batch. The same condition applies to the snapshot, live updates, deletes and replay. A filter that fully routes to an excluded group returns `42501`. Non-key predicates are rejected because updates can change those fields. The filter narrows delivery within an existing grant. It does not confer or restrict database privileges.

Keep the same filter when resuming a filtered stream. Send `{"filter":{"customer_id":"x"},"cursor":"…"}`. A different filter requires a new snapshot. The scan cursor is for the table-wide feed, even when the scan was filtered.

To resume, send the cursor as `Last-Event-ID` or as `?cursor=...`. The header has priority. With no snapshot and no cursor, a new subscription starts at the current revision. Reconnect after interruptions using bounded backoff. A cursor encodes the cluster, table and local group set. It carries no authority. Streams provide group order and bounded replay. There is no global order across different groups.

`POST /v1/scan` accepts an equality filter and a limit of 1–65,536. It returns `rows`, `revisions`, `truncated` and a change cursor. This cursor is a point in time for the groups scanned. It cannot page through results. A filtered scan may cover just one group. To initialize a complete live table, prefer `snapshot=true`. Use SQL with deterministic key ordering and a continuation predicate for paged queries.

## Handle failure

Database errors contain `code` and `message`. Malformed JSON, transport failures and middleware limits can use other response shapes.

| HTTP | Code | Meaning |
| --- | --- | --- |
| 401 | `28P01` | Missing or invalid peer token |
| 403 | `42501` | Insufficient role or ineligible destination |
| 409 | `23505` | Duplicate key or request ID collision |
| 409 | `40001` | Concurrent revision or schema conflict |
| 410 | `72000` | Expired or out-of-range cursor. Resnapshot. |
| 400 | `0A000` | Unsupported operation, including a mixed-group transaction |
| 413 | `54000` | Size limit exceeded |
| 429 | `53300` | Overload. Back off. |
| 503 | `57P03` | Quorum or service unavailable. A timed-out write may have committed. |

## Operator endpoints

The unauthenticated `GET /health/live` and `GET /health/ready` checks are subject to the peer network policy. `GET /metrics` accepts the dedicated metrics token. Reader and higher roles can inspect status and data. Writer and admin roles can mutate data. Admin-only POST endpoints are documented under [operations](./operations.md).
