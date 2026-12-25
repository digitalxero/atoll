# Try three peers

Write an order in Frankfurt, watch it arrive in Tokyo and check what Oregon can see. You need [Atoll on your PATH](./install.md), a Bash shell and an empty working directory. This runs three processes on your machine. The cloud labels let you try a rule without cloud accounts.

## Start the cluster

In terminal one, run

```sh
umask 077
atoll init --dir ./cluster
for n in 1 2 3; do
  atoll --home "./cluster/node-$n" serve >"peer-$n.log" 2>&1 &
  echo "$!" > "peer-$n.pid"
done
for attempt in {1..30}; do
  if atoll --home ./cluster/node-1 status 2>/dev/null | grep -q '"ready": true'; then break; fi
  sleep 1
done
atoll --home ./cluster/node-1 status
```

The first election takes a few seconds. Repeat the status command until `ready` is true. You can inspect the topology in `cluster/topology.toml`. Keep this directory private. It contains the cluster CA key, three sets of credentials and the local database files.

| Peer | Label | PostgreSQL | HTTPS console | Peer traffic |
| --- | --- | --- | --- | --- |
| 1 | Oregon · AWS | 7432 | 7443 | 7450 |
| 2 | Frankfurt · GCP | 7532 | 7543 | 7550 |
| 3 | Tokyo · Azure | 7632 | 7643 | 7650 |

## Watch Tokyo

In a second terminal, from the same working directory, run

```sh
atoll --home ./cluster/node-3 watch orders --snapshot
```

Wait for a `ready` event. Leave this terminal open. For a stream dedicated to just the restricted customer, use `atoll --home ./cluster/node-3 watch orders --filter '{"customer_id":"x"}' --snapshot` instead.

## Write in Frankfurt

Back in terminal one, insert two orders. The default rule excludes AWS for customer `x`. The two writes go to different voter groups.

```sh
export ATOLL_HOME="$PWD/cluster/node-2"
atoll write orders '{"customer_id":"x","id":"42","status":"paid","total":"12.50"}'
atoll write orders '{"customer_id":"demo","id":"43","status":"paid"}'
```

Tokyo receives both changes. Each successful write returns a request ID, group, revision and affected row count. Change the first order from Tokyo.

```sh
atoll --home ./cluster/node-3 sql \
  "UPDATE orders SET status='shipped' WHERE customer_id='x' AND id=42 RETURNING status"
```

## Check the rule

```sh
for n in 1 2 3; do
  atoll --home "./cluster/node-$n" scan orders --filter '{"customer_id":"x"}'
done
atoll --home ./cluster/node-1 sql "SELECT customer_id, id FROM orders"
```

Oregon returns an empty `rows` array for `x`. It sees the order for `demo`. Frankfurt and Tokyo both show order 42 as shipped. A write for `x` through Oregon must fail with code `42501`. Check it with synthetic data only.

```sh
atoll --home ./cluster/node-1 write orders '{"customer_id":"x","id":"99"}'
```

An excluded peer can still receive bytes a caller sends it. Route sensitive input to an eligible peer **before sending it**. See [row placement](./placement.md) for network isolation and quorum requirements.

## Open Reef

The [public demo](https://digitalxero.gitlab.io/atoll/demo/) uses sample data. The live console is part of each running peer.

1. Trust `cluster/ca.pem` in a temporary browser profile dedicated to the example. Keep `ca.key` private.
2. Open `https://127.0.0.1:7543/`. Check the certificate and address.
3. Run `atoll --home ./cluster/node-2 credential reader` in a private terminal. Paste the token into the local console. For edits use `writer`. For backups and leadership transfer use `admin`.
4. Sign out when done. A token belongs to a single peer.

## Connect psql

```sh
export ATOLL_HOME="$PWD/cluster/node-2"
PGPASSWORD="$(atoll credential pg-writer)" \
  PGSSLROOTCERT="$ATOLL_HOME/ca.pem" PGSSLMODE=verify-full \
  psql -X -h 127.0.0.1 -p 7532 -U atoll -d atoll \
  -c "SELECT customer_id, id, status FROM orders ORDER BY id"
```

Use [PostgreSQL compatibility](./compatibility.md) to check the supported features. For an application that needs to stay in sync, start with [live clients](./clients.md).

## Stop and restart

Press Ctrl+C in the watch terminal. In the original Bash shell stop only the three jobs you started there.

```sh
for n in 1 2 3; do
  pid=$(cat "peer-$n.pid")
  if jobs -pr | grep -qx "$pid"; then kill -TERM "$pid"; fi
done
wait
```

To reopen the same data, repeat the launch loop and status command. Run `init` only once. Remove the example CA from the temporary browser profile after the exercise.
