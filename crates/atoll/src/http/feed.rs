use super::*;
use crate::{engine::Notice, schema::Table};
use axum::{
    extract::{Path, Query},
    http::HeaderMap,
    response::{
        Sse,
        sse::{Event, KeepAlive},
    },
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures::{StreamExt, stream::select_all};
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;

pub(super) fn encode(db: &Database, table: &str, cursor: &Cursor) -> String {
    let bytes = postcard::to_stdvec(&(db.node.cluster, table, cursor)).expect("cursor encoding");
    URL_SAFE_NO_PAD.encode(bytes)
}
fn decode(db: &Database, table: &str, data: &str) -> Result<Cursor> {
    let invalid = || Fault::invalid("invalid change cursor");
    if data.len() > 4096 {
        return Err(invalid());
    }
    let bytes = URL_SAFE_NO_PAD.decode(data).map_err(|_| invalid())?;
    let ((cluster, relation, cursor), rest): ((Uuid, String, Cursor), _) =
        postcard::take_from_bytes(&bytes).map_err(|_| invalid())?;
    if !rest.is_empty() || cluster != db.node.cluster || relation != table {
        return Err(invalid());
    }
    Ok(cursor)
}
fn event(kind: &str, payload: Value) -> Event {
    let mut event = Event::default().event(kind);
    if let Some(id) = payload.get("cursor").and_then(Value::as_str) {
        event = event.id(id);
    }
    event.json_data(payload).expect("JSON value")
}
fn change(
    db: &Database,
    table: &Table,
    cursor: &mut Cursor,
    e: &crate::engine::Event,
) -> Option<Event> {
    let group = e.receipt.group;
    let last = cursor.get_mut(&group)?;
    if *last >= e.receipt.index {
        return None;
    }
    *last = e.receipt.index;
    let changes = e
        .changes
        .iter()
        .filter(|b| b.table == table.name)
        .map(|b| {
            let rows = b.rows.iter().map(|row| table.json(row)).collect::<Vec<_>>();
            json!({"table":b.table,"mode":b.mode,"rows":rows})
        })
        .collect::<Vec<_>>();
    if changes.is_empty() {
        return None;
    }
    Some(event(
        "change",
        json!({"kind":"change","cursor":encode(db,&table.name,cursor),"table":table.name,
        "request_id":e.receipt.id,"group":group,"index":e.receipt.index,"changes":changes}),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Options {
    cursor: Option<String>,
    #[serde(default)]
    snapshot: bool,
}

pub(super) async fn changes(
    State(app): State<App>,
    Path(name): Path<String>,
    Query(opts): Query<Options>,
    headers: HeaderMap,
) -> Result<impl IntoResponse> {
    let table = app.db.schema(&name).await?;
    let previous = headers.get("last-event-id").and_then(|v| v.to_str().ok());
    let since = previous
        .or(opts.cursor.as_deref())
        .map(|value| decode(&app.db, &name, value))
        .transpose()?;
    let parts = app
        .db
        .subscribe(
            table.clone(),
            since.clone(),
            opts.snapshot && previous.is_none(),
        )
        .await?;
    let mut cursor = since.unwrap_or_else(|| parts.iter().map(|p| (p.group, p.revision)).collect());
    let stream = async_stream::stream! {
        let mut live=Vec::new();
        for part in parts{
            let group=part.group;
            for chunk in part.initial.chunks(128){
                let rows=chunk.iter().map(|row|table.json(row)).collect::<Vec<_>>();
                yield Ok::<_,Infallible>(event("snapshot",json!({"kind":"snapshot","table":name,"group":group,"rows":rows})));
            }
            for entry in part.history{
                if let Some(msg)=change(&app.db,&table,&mut cursor,&entry){yield Ok(msg);}
            }
            cursor.insert(group,part.revision);
            live.push(BroadcastStream::new(part.incoming));
        }
        yield Ok(event("ready",json!({"kind":"ready","table":name,"cursor":encode(&app.db,&name,&cursor)})));
        let mut merged=select_all(live);
        while let Some(Ok(notice)) = merged.next().await {
            match notice {
                Notice::Reset => break,
                Notice::Change(entry) => {
                    if let Some(msg) = change(&app.db, &table, &mut cursor, &entry) { yield Ok(msg); }
                }
                Notice::Pipeline(entries) => {
                    for entry in entries.iter() {
                        if let Some(msg) = change(&app.db, &table, &mut cursor, entry) { yield Ok(msg); }
                    }
                }
            }
        }
        // A lagged consumer or installed snapshot must never silently skip rows.
        app.stats.reset_stream();
        yield Ok(event("reset",json!({"kind":"reset","table":name})));
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(12))))
}
