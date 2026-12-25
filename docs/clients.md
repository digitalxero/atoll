# Subscribe from an application

Use the native clients for an initial snapshot followed by ordered changes. Each connection is pinned to one peer. Before connecting, choose an endpoint and credentials inside your permitted [placement](./placement.md).

## Prepare a session

Start [three peers](./quickstart.md). In a private terminal in the same directory, set up a writer on Frankfurt. The examples below use that environment and print events until interrupted. Use disposable orders only. For a subscriber that never writes, grant a reader token.

```sh
export ATOLL_HOME="$PWD/cluster/node-2"
export ATOLL_URL=https://127.0.0.1:7543
export ATOLL_CA="$ATOLL_HOME/ca.pem"
export ATOLL_TOKEN="$(atoll credential writer)"
```

Use the [verified download helper](./install.md) in that shell for release files. The packages are attached to the [GitLab preview](https://gitlab.com/digitalxero/atoll/-/releases/v0.1.0-preview.1). Example credentials in environment variables are for local testing. Use a secret manager for deployments.

## TypeScript

Install the npm tarball and start Node with the CA already loaded. With Node 24 save the example as `orders.mts` and run `node orders.mts`.

```sh
verified digitalxero-atoll-0.1.0-preview.1.tgz
npm install ./digitalxero-atoll-0.1.0-preview.1.tgz
export NODE_EXTRA_CA_CERTS="$ATOLL_CA"
```

```ts
import { Client } from "@digitalxero/atoll"

const db = new Client(process.env.ATOLL_URL!, process.env.ATOLL_TOKEN!)
await db.write("orders", "upsert", [
  { customer_id: "demo", id: 42n, status: "paid" }
])
for await (const event of db.changes("orders", {snapshot: true})) {
  if (event.kind === "reset") break
  console.log(event)
}
```

The [TypeScript client](../clients/typescript/README.md) uses Fetch. Browser requests require a trusted CA and same-origin access. Never bundle service tokens into a public page.

## Go

Use Go 1.24 or newer. From a new module, run `go get gitlab.com/digitalxero/atoll/clients/go@v0.1.0-preview.1`. An equivalent source archive is available with `verified atoll-go-0.1.0-preview.1.tar.gz`.

```go
package main

import (
    "context"
    "fmt"
    "log"
    "os"

    atoll "gitlab.com/digitalxero/atoll/clients/go"
)

func main() {
    if err := run(context.Background()); err != nil {
        log.Fatal(err)
    }
}

func run(ctx context.Context) error {
    ca, err := os.ReadFile(os.Getenv("ATOLL_CA"))
    if err != nil { return err }
    db, err := atoll.NewClient().WithCA(ca).
        WithEndpoint(os.Getenv("ATOLL_URL")).
        WithToken(os.Getenv("ATOLL_TOKEN")).Build()
    if err != nil { return err }
    defer db.CloseIdleConnections()
    stream, err := db.Changes(ctx, "orders", "", true)
    if err != nil { return err }
    defer stream.Close()
    for {
        event, err := stream.Next()
        if err != nil { return err }
        if event["kind"] == "reset" { return fmt.Errorf("resnapshot required") }
        fmt.Println(event)
    }
}
```

See the [Go transaction builder](../clients/go/README.md) for atomic writes.

## Rust

Create a Cargo project. Use the release tag or unpack `verified atoll-client-0.1.0-preview.1.crate` and depend on its local directory. Add these dependencies to the manifest.

```toml
[dependencies]
atoll-client = { git = "https://gitlab.com/digitalxero/atoll.git", tag = "v0.1.0-preview.1" }
anyhow = "1"
futures = "0.3"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use atoll_client::{Client, Kind};
use futures::StreamExt;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let ca = std::fs::read(std::env::var("ATOLL_CA")?)?;
    let db = Client::new(&std::env::var("ATOLL_URL")?,
                         std::env::var("ATOLL_TOKEN")?, &ca)?;
    let mut changes = db.changes("orders", None, true).await?;
    while let Some(item) = changes.next().await {
        let event = item?;
        if event.kind == Kind::Reset { anyhow::bail!("resnapshot required") }
        println!("{event:?}");
    }
    Ok(())
}
```

See [Rust client examples](../clients/rust/README.md) for typed writes and server errors.

## Python

Python 3.10 and above need only the standard library and the wheel. Its pre-release version is `0.1.0a1`.

```sh
verified atoll_client-0.1.0a1-py3-none-any.whl
python3 -m venv .venv
.venv/bin/python -m pip install ./atoll_client-0.1.0a1-py3-none-any.whl
```

```python
import os
from atoll import Client

db = Client(os.environ["ATOLL_URL"], os.environ["ATOLL_TOKEN"], os.environ["ATOLL_CA"])
db.write("orders", "upsert", [{"customer_id": "demo", "id": "42", "status": "paid"}])
with db.changes("orders", snapshot=True) as feed:
    for event in feed:
        if event["kind"] == "reset":
            raise RuntimeError("resnapshot required")
        print(event, flush=True)
```

The [Python client](../clients/python/README.md) also supports parameterized SQL.

## Watch one customer

Use a key filter at an eligible peer. These calls from the four clients subscribe to the same restricted subset. Keep the filter identical when reconnecting.

| Client | Initial subscription |
| --- | --- |
| TypeScript | `db.changes("orders", {snapshot: true, filter: {customer_id: "x"}})` |
| Go | `db.ChangesWhere(ctx, "orders", map[string]any{"customer_id":"x"}, "", true)` |
| Rust | `db.changes_where("orders", serde_json::json!({"customer_id":"x"}), None, true).await?` |
| Python | `db.changes("orders", snapshot=True, filter={"customer_id":"x"})` |

In Reef, open **Changes**, choose `customer_id` from **Watch**, enter `x` and start the stream. Pause before changing the key. A new filter clears the old cursor and starts a new snapshot.

## Keep local state consistent

1. Stage the snapshot chunks. Publish the staged copy when `ready` arrives. A disconnect before that point requires a new snapshot.
2. Apply all changes for an event together, keyed by the full primary key. Save its cursor atomically with that update. The stream orders events within each group.
3. On a transient disconnect, retry with backoff and the last applied cursor. Pass `cursor` instead of requesting a snapshot. Replays can occur after a consumer crash.
4. On `reset`, expired history (`72000`), or a change of cluster or authorized groups, discard the cached table and request a new snapshot.

See [the native contract](./protocol.md) for wire examples, retry limits and the difference between independent writes and atomic batches. Remove test credentials from your shell with `unset ATOLL_TOKEN`.
