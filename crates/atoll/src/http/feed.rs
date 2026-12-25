use super::*;
use crate::{
    engine::{Filter, Notice},
    schema::Table,
};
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
    scope: &str,
    filter: &Filter,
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
        .filter_map(|b| {
            let rows = b
                .rows
                .iter()
                .filter(|row| filter.iter().all(|(i, value)| row.get(*i) == Some(value)))
                .map(|row| table.json(row))
                .collect::<Vec<_>>();
            (!rows.is_empty()).then(|| json!({"table":b.table,"mode":b.mode,"rows":rows}))
        })
        .collect::<Vec<_>>();
    if changes.is_empty() {
        return None;
    }
    Some(event(
        "change",
        json!({"kind":"change","cursor":encode(db,scope,cursor),"table":table.name,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Subscription {
    filter: Map<String, Value>,
    #[serde(default)]
    snapshot: bool,
    cursor: Option<String>,
}

pub(super) async fn filtered_changes(
    State(app): State<App>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Json(req): Json<Subscription>,
) -> Result<Response> {
    stream(
        app,
        name,
        Options {
            cursor: req.cursor,
            snapshot: req.snapshot,
        },
        headers,
        req.filter,
    )
    .await
}

pub(super) async fn changes(
    State(app): State<App>,
    Path(name): Path<String>,
    Query(opts): Query<Options>,
    headers: HeaderMap,
) -> Result<Response> {
    stream(app, name, opts, headers, Map::new()).await
}

async fn stream(
    app: App,
    name: String,
    opts: Options,
    headers: HeaderMap,
    values: Map<String, Value>,
) -> Result<Response> {
    let table = app.db.schema(&name).await?;
    let filter = super::filter_fields(&table, values)?;
    // A resumed subset must never silently become a different query. Keep
    // raw key values out of cursors, request URLs and access logs.
    let scope = if filter.is_empty() {
        name.clone()
    } else {
        let data = postcard::to_stdvec(&filter).map_err(|_| Fault::internal())?;
        format!("{name}/{}", crate::config::hash(&data))
    };
    let previous = headers.get("last-event-id").and_then(|v| v.to_str().ok());
    let since = previous
        .or(opts.cursor.as_deref())
        .map(|value| decode(&app.db, &scope, value))
        .transpose()?;
    let parts = app
        .db
        .subscribe_where(
            table.clone(),
            since.clone(),
            opts.snapshot && previous.is_none(),
            filter.clone(),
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
                if let Some(msg)=change(&app.db,&table,&scope,&filter,&mut cursor,&entry){yield Ok(msg);}
            }
            cursor.insert(group,part.revision);
            live.push(BroadcastStream::new(part.incoming));
        }
        yield Ok(event("ready",json!({"kind":"ready","table":name,"cursor":encode(&app.db,&scope,&cursor)})));
        let mut merged=select_all(live);
        while let Some(Ok(notice)) = merged.next().await {
            match notice {
                Notice::Reset => break,
                Notice::Change(entry) => {
                    if let Some(msg) = change(&app.db, &table, &scope, &filter, &mut cursor, &entry) { yield Ok(msg); }
                }
                Notice::Pipeline(entries) => {
                    for entry in entries.iter() {
                        if let Some(msg) = change(&app.db, &table, &scope, &filter, &mut cursor, entry) { yield Ok(msg); }
                    }
                }
            }
        }
        // A lagged consumer or installed snapshot must never silently skip rows.
        app.stats.reset_stream();
        yield Ok(event("reset",json!({"kind":"reset","table":name})));
    };
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(12)))
        .into_response())
}
