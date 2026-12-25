//! HTTPS-only native protocol and local control plane.
mod console;
mod feed;
use crate::{
    config::{Role, Tls},
    engine::{Action, Batch, Cursor, Database, Jobs, Mode, Receipt, Transaction},
    error::{Fault, Result},
    schema::{MAX_COMMAND, MAX_RESULT, MAX_ROWS},
    telemetry::Telemetry,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use hyper_util::{
    rt::{TokioExecutor, TokioIo, TokioTimer},
    server::conn::auto::Builder,
    service::TowerToHyperService,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, watch},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

#[derive(Clone)]
struct App {
    db: Arc<Database>,
    stats: Arc<Telemetry>,
    backup: Arc<Semaphore>,
    readiness: watch::Receiver<bool>,
    work: Arc<Semaphore>,
}
impl IntoResponse for Fault {
    fn into_response(self) -> Response {
        let code = match self.code.as_str() {
            "42501" => StatusCode::FORBIDDEN,
            "28P01" => StatusCode::UNAUTHORIZED,
            "42P01" => StatusCode::NOT_FOUND,
            "23505" | "40001" | "42P07" => StatusCode::CONFLICT,
            "72000" => StatusCode::GONE,
            "54000" => StatusCode::PAYLOAD_TOO_LARGE,
            "57P03" => StatusCode::SERVICE_UNAVAILABLE,
            "53300" => StatusCode::TOO_MANY_REQUESTS,
            "XX000" => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::BAD_REQUEST,
        };
        (code, Json(self)).into_response()
    }
}
async fn authorize(State(app): State<App>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let (required, name) = match path {
        "/metrics" => (Role::Metrics, "http.read"),
        "/v1/write" | "/v1/transaction" | "/v1/pipeline" => (Role::Writer, "http.write"),
        "/v1/sql" => (Role::Reader, "http.sql"),
        p if p.starts_with("/v1/admin/") => (Role::Admin, "http.admin"),
        p if p.starts_with("/v1/changes/") => (Role::Reader, "http.changes"),
        _ => (Role::Reader, "http.read"),
    };
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let role = token.and_then(|v| app.db.node.access.role(v));
    if role.is_none_or(|r| r < required) {
        app.stats.begin("http.auth", None).finish(false);
        return if role.is_some() {
            Fault::new("42501", "insufficient privileges").into_response()
        } else {
            let mut res = Fault::new("28P01", "a valid peer token is required").into_response();
            res.headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            res
        };
    }
    let _permit = match app.work.try_acquire() {
        Ok(permit) => permit,
        Err(_) => return Fault::overloaded().into_response(),
    };
    let metric = app.stats.begin(name, Some(req.headers()));
    req.extensions_mut().insert(role.unwrap());
    let mut response = timeout(Duration::from_secs(123), next.run(req))
        .await
        .unwrap_or_else(|_| Fault::unavailable().into_response());
    metric.finish(response.status().is_success());
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}
fn router(app: App) -> Router {
    Router::new()
        .route("/metrics", get(metrics))
        .route("/v1/status", get(status))
        .route("/v1/tables", get(tables))
        .route("/v1/placement", post(placement))
        .route("/v1/scan", post(scan))
        .route("/v1/sql", post(sql))
        .route("/v1/write", post(write))
        .route("/v1/pipeline", post(pipeline))
        .route("/v1/transaction", post(transaction))
        .route(
            "/v1/changes/{table}",
            get(feed::changes).post(feed::filtered_changes),
        )
        .route("/v1/admin/backup", post(backup))
        .route("/v1/admin/checksums", post(checksums))
        .route("/v1/admin/checkpoint", post(checkpoint))
        .route("/v1/admin/transfer", post(transfer))
        .route_layer(middleware::from_fn_with_state(app.clone(), authorize))
        .merge(console::routes())
        .route("/health/live", get(|| async { StatusCode::OK }))
        .route("/health/ready", get(ready))
        .layer(DefaultBodyLimit::max(MAX_COMMAND))
        .with_state(app)
}
async fn ready(State(app): State<App>) -> StatusCode {
    if *app.readiness.borrow() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}
async fn status(
    State(app): State<App>,
    axum::Extension(role): axum::Extension<Role>,
) -> Json<Value> {
    let node = &app.db.node;
    Json(json!({
        "role":role,"otlp":app.stats.exporting(),"tls_phase":node.tls_phase(),
        "version":env!("CARGO_PKG_VERSION"),"cluster":node.cluster,"node":node.me(),
        "peers":node.topology.peers,"groups":app.db.status(),
        "ready":*app.readiness.borrow(),"metrics":app.stats.samples(&app.db),
    }))
}
async fn metrics(State(app): State<App>) -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        app.stats.prometheus(&app.db),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Placement {
    table: String,
    values: Map<String, Value>,
}
async fn placement(State(app): State<App>, Json(req): Json<Placement>) -> Result<Json<Value>> {
    let t = app.db.schema(&req.table).await?;
    let mut row = vec![None; t.columns.len()];
    for (name, value) in req.values {
        let idx = t.index(&name)?;
        row[idx] = t.columns[idx].kind.from_json(&value)?;
    }
    let id = app.db.layout.route(&t.name, &row)?;
    let g = &app.db.layout.groups[&id];
    Ok(Json(
        json!({"group":g.id,"voters":g.voters,"local":g.voters.contains(&app.db.node.node)}),
    ))
}
async fn tables(State(app): State<App>) -> Result<Json<Value>> {
    let schemas = app.db.schemas().await?;
    let tables = schemas
        .values()
        .map(|t| json!({"schema":t,"local_groups":app.db.hosted(&t.name)}))
        .collect::<Vec<_>>();
    Ok(Json(json!({"tables":tables})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    #[serde(default)]
    groups: Vec<u64>,
}
async fn backup(
    State(app): State<App>,
    Json(req): Json<Backup>,
) -> Result<Json<crate::engine::backup::Manifest>> {
    let _permit = app.backup.try_acquire().map_err(|_| Fault::overloaded())?;
    let manifest = app.db.backup(req.groups).await?;
    tracing::info!(operation="backup",backup=%manifest.backup,"backup completed on local storage");
    Ok(Json(manifest))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyTable {
    table: String,
    #[serde(default)]
    groups: Vec<u64>,
}
async fn checksums(State(app): State<App>, Json(req): Json<VerifyTable>) -> Result<Json<Value>> {
    let guard = app
        .backup
        .clone()
        .try_acquire_owned()
        .map_err(|_| Fault::overloaded())?;
    let rows = tokio::spawn(async move {
        let _guard = guard;
        app.db.checksums(&req.table, &req.groups).await
    })
    .await
    .map_err(|_| Fault::internal())??;
    Ok(Json(json!({"algorithm":"atoll-rows-v1","groups":rows})))
}
async fn checkpoint(State(app): State<App>) -> Result<Json<Value>> {
    let indices = app.db.checkpoint().await?;
    tracing::info!(
        operation = "checkpoint",
        groups = indices.len(),
        "admin operation completed"
    );
    Ok(Json(json!({"checkpoints":indices})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    group: u64,
    to: u64,
}
async fn transfer(State(app): State<App>, Json(req): Json<Transfer>) -> Result<impl IntoResponse> {
    app.db.transfer(req.group, req.to).await?;
    tracing::info!(
        operation = "transfer",
        group = req.group,
        to = req.to,
        "admin operation requested"
    );
    Ok((StatusCode::ACCEPTED, Json(json!({"requested":true}))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write {
    table: String,
    mode: Mode,
    rows: Vec<Value>,
    #[serde(default = "Uuid::new_v4")]
    request_id: Uuid,
    expect: Option<u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    table: String,
    mode: Mode,
    rows: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Atomic {
    batches: Vec<Input>,
    #[serde(default = "Uuid::new_v4")]
    request_id: Uuid,
    expect: Option<u64>,
}
async fn write(state: State<App>, Json(req): Json<Write>) -> Result<Json<Receipt>> {
    let Write {
        table,
        mode,
        rows,
        request_id,
        expect,
    } = req;
    transaction(
        state,
        Json(Atomic {
            batches: vec![Input { table, mode, rows }],
            request_id,
            expect,
        }),
    )
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pipeline {
    writes: Vec<Write>,
}

async fn pipeline(State(app): State<App>, Json(req): Json<Pipeline>) -> Result<Json<Value>> {
    if req.writes.len() > crate::engine::state::MAX_PIPELINE
        || req.writes.iter().map(|w| w.rows.len()).sum::<usize>() > MAX_ROWS
    {
        return Err(Fault::too_large());
    }
    let mut writes = Vec::with_capacity(req.writes.len());
    let mut ids = Vec::with_capacity(req.writes.len());
    for w in req.writes {
        let t = app.db.schema(&w.table).await?;
        let rows = w
            .rows
            .into_iter()
            .map(|row| t.json_row(&row, w.mode == Mode::Delete).map(Arc::new))
            .collect::<Result<Vec<_>>>()?;
        ids.push(w.request_id);
        writes.push(Transaction {
            id: w.request_id,
            expect: w.expect,
            action: Action::Apply(vec![Batch {
                table: w.table,
                mode: w.mode,
                rows,
            }]),
        });
    }
    let results = app
        .db
        .pipeline(writes)
        .await?
        .into_iter()
        .zip(ids)
        .map(|(outcome, id)| match outcome {
            Ok(receipt) => json!(receipt),
            Err(error) => json!({"id":id,"code":error.code,"message":error.message}),
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({"results":results})))
}

async fn transaction(State(app): State<App>, Json(req): Json<Atomic>) -> Result<Json<Receipt>> {
    if req.batches.len() > 1024
        || req.batches.iter().map(|b| b.rows.len()).sum::<usize>() > MAX_ROWS
    {
        return Err(Fault::too_large());
    }
    let mut batches = Vec::new();
    for batch in req.batches {
        let t = app.db.schema(&batch.table).await?;
        let rows = batch
            .rows
            .into_iter()
            .map(|value| t.json_row(&value, batch.mode == Mode::Delete).map(Arc::new))
            .collect::<Result<Vec<_>>>()?;
        batches.push(Batch {
            table: batch.table,
            mode: batch.mode,
            rows,
        });
    }
    let tx = Transaction {
        id: req.request_id,
        expect: req.expect,
        action: Action::Apply(batches),
    };
    Ok(Json(app.db.commit(tx).await?))
}
fn page() -> usize {
    1000
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scan {
    table: String,
    #[serde(default)]
    filter: Map<String, Value>,
    #[serde(default = "page")]
    limit: usize,
}
async fn scan(State(app): State<App>, Json(req): Json<Scan>) -> Result<Response> {
    if !(1..=MAX_ROWS).contains(&req.limit) {
        return Err(Fault::invalid("scan limit must be 1..65536"));
    }
    let table = app.db.schema(&req.table).await?;
    let filter = filter_fields(&table, req.filter)?;
    let mut cursor = app.db.feed_positions(&table.name);
    let parts = app.db.select(table.clone(), filter, req.limit + 1).await?;
    let mut revisions = Cursor::new();
    let mut rows = Vec::new();
    let mut truncated = false;
    let mut bytes = 0usize;
    for part in parts {
        cursor.insert(part.group, part.revision);
        revisions.insert(part.group, part.revision);
        for row in part.rows {
            if rows.len() == req.limit {
                truncated = true;
                break;
            }
            bytes += row
                .iter()
                .map(|v| v.as_ref().map_or(1, |v| v.len()))
                .sum::<usize>();
            if bytes > MAX_RESULT {
                return Err(Fault::too_large());
            }
            rows.push(table.json(&row));
        }
    }
    let cursor = feed::encode(&app.db, &table.name, &cursor);
    let result = serde_json::to_vec(
        &json!({"rows":rows,"cursor":cursor,"truncated":truncated,"revisions":revisions}),
    )
    .map_err(|_| Fault::internal())?;
    if result.len() > MAX_RESULT {
        return Err(Fault::too_large());
    }
    Ok(([(header::CONTENT_TYPE, "application/json")], result).into_response())
}
fn filter_fields(
    table: &crate::schema::Table,
    input: Map<String, Value>,
) -> Result<crate::engine::Filter> {
    let mut filter = Vec::with_capacity(input.len());
    for (name, value) in input {
        let i = table.index(&name)?;
        filter.push((i, table.columns[i].kind.from_json(&value)?));
    }
    filter.sort_unstable_by_key(|(i, _)| *i);
    Ok(filter)
}

pub async fn start(
    db: Arc<Database>,
    tls: &Tls,
    stats: Arc<Telemetry>,
    capacity: Arc<Semaphore>,
    jobs: &mut Jobs,
    mut stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let socket = TcpListener::bind(db.node.listen(db.node.me().api)).await?;
    let (tx, readiness) = watch::channel(false);
    let mut quit = stop.clone();
    let probe = db.clone();
    jobs.spawn(async move{
        let mut interval=tokio::time::interval(Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop{
            tokio::select!{
                _=quit.changed()=>break,
                _=interval.tick()=>{
                    let ok=matches!(timeout(Duration::from_millis(950),probe.ready()).await,Ok(Ok(())));
                    tx.send_replace(ok);
                }
            }
        }
        Ok(())
    });
    let node = db.node.clone();
    let app = router(App {
        backup: Arc::new(Semaphore::new(1)),
        work: Arc::new(Semaphore::new(db.node.max_connections.min(128))),
        db,
        stats: stats.clone(),
        readiness,
    });
    let accept = TlsAcceptor::from(tls.client_api.clone());
    jobs.spawn(async move{
        let mut clients=JoinSet::new();
        loop{
            tokio::select!{
                _=stop.changed()=>break,
                Some(_)=clients.join_next()=>{},
                pair=socket.accept()=>{
                    let (socket,source) = pair?;
                    if !node.accepts_client(source.ip()) {
                        stats.begin("http.auth",None).finish(false);
                        continue;
                    }
                    let Ok(slot)=capacity.clone().try_acquire_owned()else{continue};
                    let (app,stats,accept)=(app.clone(),stats.clone(),accept.clone());
                    clients.spawn(async move{
                        let _slot=slot;
                        let _connection=stats.accept();
                        let _=socket.set_nodelay(true);
                        let Ok(Ok(stream))=timeout(Duration::from_secs(8),accept.accept(socket)).await else{return};
                        let mut builder=Builder::new(TokioExecutor::new());
                        builder.http1().timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(10));
                        builder.http2().timer(TokioTimer::new()).max_concurrent_streams(64);
                        let _=builder.serve_connection(TokioIo::new(stream),TowerToHyperService::new(app)).await;
                    });
                }
            }
        }
        clients.shutdown().await;
        Ok(())
    });
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sql {
    sql: String,
    #[serde(default)]
    params: Vec<Value>,
}
async fn sql(
    State(app): State<App>,
    axum::Extension(role): axum::Extension<Role>,
    Json(req): Json<Sql>,
) -> Result<Json<Value>> {
    use crate::sql::Session;
    let mut statements = Session::parse(&req.sql)?;
    if statements.len() != 1 {
        return Err(Fault::syntax(
            "the native SQL endpoint accepts one statement",
        ));
    }
    let mut session = Session::new(app.db, role, 0, "atoll");
    let plan = session.prepare(statements.remove(0), vec![]).await?;
    if !plan.native_allowed() {
        return Err(Fault::unsupported(
            "use PostgreSQL for session commands or COPY",
        ));
    }
    if req.params.len() != plan.params.len() {
        return Err(Fault::invalid("parameter count mismatch"));
    }
    let params = plan
        .params
        .iter()
        .zip(req.params)
        .map(|(kind, val)| kind.from_json(&val))
        .collect::<Result<Vec<_>>>()?;
    Ok(Json(session.execute(&plan, &params).await?.json()))
}
