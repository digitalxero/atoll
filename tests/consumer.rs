#![forbid(unsafe_code)]
// Compile outside the workspace against the packaged crate.
use atoll_client::{Client, Kind, Mode};
use futures::StreamExt;
use serde_json::json;
use std::env;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = Client::new(
        &env::var("ATOLL_URL")?,
        env::var("ATOLL_TOKEN")?,
        &std::fs::read(env::var("ATOLL_CA")?)?,
    )?;
    assert_eq!(db.status().await?["ready"], true);
    let key = json!({"customer_id":"sdk-rust"});
    let mut live = db.changes_where("orders", key.clone(), None, true).await?;
    let cursor = loop {
        let event = live.next().await.expect("initial sync")?;
        if event.kind == Kind::Ready {
            break event.cursor.expect("initial cursor");
        }
    };
    let row = json!({"customer_id":"sdk-rust","id":"9007199254740993","status":"東京"});
    let receipt = db
        .write("orders", Mode::Insert, std::slice::from_ref(&row))
        .await?;
    let event = live.next().await.expect("live write")?;
    assert_eq!(event.request_id, Some(receipt.id));
    assert_eq!(event.changes[0].rows[0]["status"], row["status"]);
    drop(live);
    let mut replay = db
        .changes_where("orders", key, Some(&cursor), false)
        .await?;
    assert_eq!(
        replay.next().await.expect("resumed write")?.request_id,
        Some(receipt.id)
    );
    assert_eq!(
        replay.next().await.expect("resumed cursor")?.kind,
        Kind::Ready
    );
    let result = db
        .sql(
            "SELECT id FROM orders WHERE customer_id=$1",
            &[json!("sdk-rust")],
        )
        .await?;
    assert_eq!(result["rows"], json!([["9007199254740993"]]));
    Ok(())
}
