# Atoll for Rust

Use the `atoll-client` package from the workspace or the GitLab release tag.
It uses Tokio, reqwest, rustls and the supplied cluster CA. Each client
connects to one HTTPS origin. Errors returned by the server downcast to
`atoll_client::ServerError`.

```rust,no_run
use atoll_client::{Client, Kind, Mode};
use futures::StreamExt;
use serde_json::json;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let url = std::env::var("ATOLL_URL")?;
    let pem = std::fs::read(std::env::var("ATOLL_CA")?)?;
    let db = Client::new(&url, std::env::var("ATOLL_TOKEN")?, &pem)?;
    db.write("orders", Mode::Upsert, &[json!({
        "customer_id": "demo", "id": "42", "status": "sent"
    })]).await?;
    let mut events = db.changes("orders", None, true).await?;
    while let Some(item) = events.next().await {
        let event = item?;
        if event.kind == Kind::Reset { break }
        println!("{:?}", event.kind);
    }
    Ok(())
}
```

Save the cursor after applying a ready or change event. Reconnect with
`db.changes("orders", Some(&cursor), false)`. On reset or SQLSTATE 72000,
discard the cached table and request a fresh snapshot. Use `write_with_id`
for idempotent retries within the receipt window. The body must stay identical.
