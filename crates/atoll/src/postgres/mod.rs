//! PostgreSQL v3 frontend and backend messages over TLS with SCRAM-SHA-256.
//! Use pgwire's protocol negotiation and authentication. One task owns each
//! session, including statements, portals, COPY state and transaction status.
mod copy;
mod fastpath;
mod types;
mod wire;
use crate::{
    config::{Node, Role, SCRAM_ROUNDS, Tls},
    engine::{Database, Jobs},
    error::Fault,
    schema::MAX_COMMAND,
    sql::Session,
    telemetry::Telemetry,
};
use anyhow::Result;
use bytes::BytesMut;
use futures::{SinkExt, StreamExt};
use pgwire::{
    api::{
        ClientInfo, PgWireConnectionState,
        auth::{
            AuthSource, DefaultServerParameterProvider, LoginInfo, Password, StartupHandler,
            sasl::{
                SASLAuthStartupHandler,
                scram::{ScramAuth, ScramSecret},
            },
        },
    },
    error::{ErrorInfo, PgWireError, PgWireResult},
    messages::{
        DecodeContext, PgWireBackendMessage as Back, PgWireFrontendMessage as Front,
        startup::SecretKey,
    },
    tokio::server::{MaybeTls, negotiate_tls},
};
use std::{io, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, broadcast, watch},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::TlsAcceptor;
use tokio_util::codec::{Decoder, Encoder, Framed};

struct Login(Arc<Node>);
impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Atoll SCRAM source")
    }
}
fn auth_failed() -> PgWireError {
    PgWireError::InvalidPassword(String::new())
}
#[async_trait::async_trait]
impl AuthSource for Login {
    async fn get_password(&self, _: &LoginInfo) -> PgWireResult<Password> {
        Err(auth_failed())
    }
    async fn get_scram_secret(&self, login: &LoginInfo) -> PgWireResult<(ScramSecret, Option<()>)> {
        let verifier = match login.user() {
            Some("atoll") => &self.0.access.atoll,
            Some("reader") => &self.0.access.reader_sql,
            _ => return Err(auth_failed()),
        };
        Ok((verifier.material().map_err(|_| auth_failed())?, None))
    }
}
struct Codec(DecodeContext);
enum Frame {
    Standard(Front),
    Function(bytes::Bytes),
}
impl Decoder for Codec {
    type Item = Frame;
    type Error = PgWireError;
    fn decode(&mut self, src: &mut BytesMut) -> PgWireResult<Option<Frame>> {
        if src.len() >= 5 {
            let len = u32::from_be_bytes(src[1..5].try_into().unwrap()) as usize;
            if len < 4 {
                return Err(PgWireError::InvalidMessageLength(len));
            }
            if len > MAX_COMMAND + 4096 {
                return Err(PgWireError::MessageTooLarge(MAX_COMMAND + 4096, len));
            }
            // pgwire has no FunctionCall variant. Keep frame boundaries even
            // when a legacy call and a query arrive in the same TLS record.
            if src[0] == b'F' {
                if src.len() < len + 1 {
                    return Ok(None);
                }
                return Ok(Some(Frame::Function(
                    src.split_to(len + 1).freeze().slice(5..),
                )));
            }
        }
        Ok(Front::decode(src, &self.0)?.map(Frame::Standard))
    }
}
impl Encoder<Back> for Codec {
    type Error = io::Error;
    fn encode(&mut self, item: Back, dst: &mut BytesMut) -> io::Result<()> {
        item.encode(dst).map_err(Into::into)
    }
}
type Socket = Framed<MaybeTls, Codec>;
type Cancel = (i32, SecretKey);
type Notification = (i32, String, String);
struct Shared {
    db: Arc<Database>,
    tls: TlsAcceptor,
    cert: Vec<u8>,
    stats: Arc<Telemetry>,
    cancels: broadcast::Sender<Cancel>,
    notifications: broadcast::Sender<Notification>,
}
fn report(severity: &str, error: Fault) -> Back {
    Back::ErrorResponse(
        ErrorInfo::new(
            severity.into(),
            error.code,
            error.message.replace('\0', "\u{fffd}"),
        )
        .into(),
    )
}
async fn authenticate(
    shared: &Shared,
    tcp: TcpStream,
) -> Result<Option<(Socket, Session, Cancel)>> {
    let Some(mut socket) = negotiate_tls::<()>(tcp, Some(shared.tls.clone())).await? else {
        return Ok(None);
    };
    let Some(msg) = socket.next().await.transpose()? else {
        return Ok(None);
    };
    if let Front::CancelRequest(c) = msg {
        let _ = shared.cancels.send((c.pid, c.secret_key));
        return Ok(None);
    }
    if !socket.is_secure() {
        socket
            .send(report("FATAL", Fault::new("28000", "Atoll requires TLS")))
            .await?;
        return Ok(None);
    }
    let Front::Startup(startup) = &msg else {
        return Ok(None);
    };
    let user = startup.parameters.get("user").cloned().unwrap_or_default();
    let database = startup
        .parameters
        .get("database")
        .cloned()
        .unwrap_or_else(|| user.clone());
    if startup
        .parameters
        .get("replication")
        .is_some_and(|v| !matches!(v.as_str(), "false" | "0" | "off"))
    {
        socket
            .send(report(
                "FATAL",
                Fault::unsupported("PostgreSQL WAL streaming is unavailable"),
            ))
            .await?;
        return Ok(None);
    }
    if !matches!(database.as_str(), "atoll" | "postgres" | "reader") {
        socket
            .send(report("FATAL", Fault::new("3D000", "unknown database")))
            .await?;
        return Ok(None);
    }
    if startup.parameters.get("client_encoding").is_some_and(|s| {
        !matches!(
            s.trim_matches('\'').to_uppercase().as_str(),
            "UTF8" | "UTF-8" | "UNICODE"
        )
    }) {
        socket
            .send(report("FATAL", Fault::unsupported("UTF8 is required")))
            .await?;
        return Ok(None);
    }
    let mut scram = ScramAuth::new(Arc::new(Login(shared.db.node.clone())));
    scram.set_iterations(SCRAM_ROUNDS);
    scram.configure_certificate(&shared.cert)?;
    let mut params = DefaultServerParameterProvider::default();
    params.server_version = format!("16.0 (Atoll {})", env!("CARGO_PKG_VERSION"));
    params.is_superuser = false;
    params.default_transaction_read_only = user == "reader";
    params.scram_iterations = SCRAM_ROUNDS;
    params.time_zone = "UTC".into();
    params.date_style = "ISO, MDY".into();
    params.session_authorization = Some(user.clone());
    let startup = SASLAuthStartupHandler::new(Arc::new(params)).with_scram(scram);
    let mut current = msg;
    loop {
        if let Err(err) = startup.on_startup(&mut socket, current).await {
            let failure = if matches!(err, PgWireError::UnsupportedProtocolVersion(..)) {
                Fault::new("0A000", "unsupported protocol version")
            } else {
                Fault::new("28P01", "password authentication failed")
            };
            socket.send(report("FATAL", failure)).await?;
            return Ok(None);
        }
        if matches!(socket.state(), PgWireConnectionState::ReadyForQuery) {
            break;
        }
        let Some(next @ Front::PasswordMessageFamily(_)) = socket.next().await.transpose()? else {
            return Ok(None);
        };
        current = next;
    }
    let identity = socket.pid_and_secret_key();
    let role = match user.as_str() {
        "atoll" => Role::Writer,
        "reader" => Role::Reader,
        _ => return Ok(None),
    };
    let session = Session::new(shared.db.clone(), role, identity.0, &database);
    let mut context = DecodeContext::new(socket.protocol_version());
    context.awaiting_frontend_ssl = false;
    context.awaiting_frontend_startup = false;
    Ok(Some((
        socket.map_codec(|_| Codec(context)),
        session,
        identity,
    )))
}
async fn connection(shared: Arc<Shared>, tcp: TcpStream) -> Result<()> {
    let timer = shared.stats.begin("postgres.auth", None);
    let login = timeout(Duration::from_secs(10), authenticate(&shared, tcp)).await??;
    timer.finish(login.is_some());
    if let Some((socket, session, identity)) = login {
        wire::Connection::new(shared, socket, session, identity)
            .run()
            .await?;
    }
    Ok(())
}
pub async fn start(
    db: Arc<Database>,
    tls: &Tls,
    stats: Arc<Telemetry>,
    capacity: Arc<Semaphore>,
    jobs: &mut Jobs,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let listener = TcpListener::bind(db.node.listen(db.node.me().pg)).await?;
    let shared = Arc::new(Shared {
        db,
        tls: TlsAcceptor::from(tls.postgres.clone()),
        cert: tls.cert.clone(),
        stats,
        cancels: broadcast::channel(128).0,
        notifications: broadcast::channel(512).0,
    });
    jobs.spawn(async move{
        let mut sessions=JoinSet::new();
        loop{
            tokio::select!{
                _=stop.changed()=>break,
                Some(result)=sessions.join_next()=>if let Err(err)=result{tracing::error!(panic=err.is_panic(),"SQL session terminated");},
                result=listener.accept()=>{
                    let (tcp,source) = result?;
                    if !shared.db.node.accepts_client(source.ip()) {
                        shared.stats.begin("postgres.auth",None).finish(false);
                        continue;
                    }
                    let Ok(slot)=capacity.clone().try_acquire_owned()else{continue};
                    let shared=shared.clone();
                    sessions.spawn(async move{
                        let _slot=slot;
                        let _session=shared.stats.accept();
                        if connection(shared,tcp).await.is_err(){tracing::debug!("SQL connection closed");}
                    });
                }
            }
        }
        sessions.shutdown().await;
        Ok(())
    });
    Ok(())
}

pub(crate) fn oid(k: crate::schema::Kind) -> u32 {
    types::pg_type(k).oid()
}
