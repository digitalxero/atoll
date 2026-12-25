#![forbid(unsafe_code)]
mod bench;

// Network tasks and voter threads allocate concurrently. Keep the musl
// release's allocator private to the binary so SDK consumers keep their own.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

use anyhow::{Context, Result, ensure};
use atoll::config::identity::{self, Phase};
use atoll::{
    config::{Credentials, Node, Topology, provision},
    service,
};
use atoll_client::{Client, Mode};
use clap::{Parser, Subcommand, ValueEnum};
use futures::StreamExt;
use serde_json::Value;
use std::{
    fs,
    io::{self, Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
};
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

#[derive(Parser)]
#[command(
    name = "atoll",
    version,
    about = "Atoll • active read/write peers with placement-aware replication"
)]
struct Options {
    /// Node directory for the server or local client.
    #[arg(
        long,
        global = true,
        env = "ATOLL_HOME",
        default_value = "./cluster/node-1"
    )]
    home: PathBuf,
    #[command(subcommand)]
    command: Command,
}
#[derive(Clone, Copy, ValueEnum)]
enum WriteMode {
    Insert,
    Upsert,
    Update,
    Delete,
}
#[derive(Clone, Copy, ValueEnum)]
enum Credential {
    Reader,
    Writer,
    Admin,
    Metrics,
    PgWriter,
    PgReader,
}
#[derive(Subcommand)]
enum Certificates {
    /// Generate new CA and node-specific bundles in a new directory.
    Issue {
        #[arg(long)]
        dir: PathBuf,
    },
    /// Trust both generations. Complete on every voter before activation.
    Prepare {
        #[arg(long)]
        bundle: PathBuf,
    },
    /// Switch this stopped peer to its new leaf certificate and key.
    Activate {
        #[arg(long)]
        bundle: PathBuf,
    },
    /// Remove the old CA and pins after all voters have switched.
    Finalize {
        #[arg(long)]
        bundle: PathBuf,
    },
    /// Finish an interrupted install before restarting the peer.
    Resume,
}
#[derive(Subcommand)]
enum Command {
    /// Issue and apply a rolling replacement of pinned TLS identities.
    Tls {
        #[command(subcommand)]
        command: Certificates,
    },
    /// Print an editable topology file. No credentials are included.
    Example {
        #[arg(long, default_value_t = 3)]
        peers: u16,
        #[arg(long, default_value_t = 7432)]
        port: u16,
    },
    /// Bootstrap a new cluster in an empty directory.
    Init {
        #[arg(long, default_value = "./cluster")]
        dir: PathBuf,
        #[arg(long, default_value_t = 3, conflicts_with = "spec")]
        peers: u16,
        #[arg(long, default_value_t = 7432, conflicts_with = "spec")]
        port: u16,
        #[arg(long)]
        spec: Option<PathBuf>,
        /// Require verified backup data for every group prior to serving.
        #[arg(long)]
        restore_manifest: Vec<PathBuf>,
        #[arg(long, default_value = "127.0.0.1")]
        bind: IpAddr,
    },
    /// Serve a previously provisioned node.
    Serve,
    /// Output one local secret from client.toml. Keep stdout private.
    Credential {
        #[arg(value_enum)]
        role: Credential,
    },
    /// Replace all six client secrets on a stopped peer. Restart to activate.
    RotateCredentials {
        /// Finish installing a pair left by an interrupted rotation.
        #[arg(long)]
        resume: bool,
    },
    /// Start a single-node service. Only bootstrap when the directory is empty.
    Run {
        #[arg(long, default_value = "./data")]
        dir: PathBuf,
        #[arg(long, default_value_t = 7432)]
        port: u16,
        #[arg(long, default_value = "127.0.0.1")]
        bind: IpAddr,
    },
    /// Inspect the local peer, Raft groups and autoscaling signals.
    Status,
    /// List schemas and the groups visible at this peer.
    Tables,
    /// Execute one SQL statement. Read from standard input by default.
    Sql {
        sql: Option<String>,
        #[arg(long, default_value = "[]")]
        params: String,
    },
    /// Insert, upsert, update, or delete JSON rows. Read from stdin by default.
    Write {
        table: String,
        rows: Option<String>,
        #[arg(long, value_enum, default_value = "insert")]
        mode: WriteMode,
        #[arg(long)]
        request_id: Option<Uuid>,
    },
    /// Fetch rows matching a JSON object of equality predicates.
    Scan {
        table: String,
        #[arg(long, default_value = "{}")]
        filter: String,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Subscribe to live changes, optionally from a previous cursor.
    Watch {
        table: String,
        /// Match immutable primary key columns.
        #[arg(long, default_value = "{}")]
        filter: String,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long, conflicts_with = "cursor")]
        snapshot: bool,
    },
    /// Save authorized groups on the peer's disk. All local groups by default.
    Backup {
        #[arg(long)]
        group: Vec<u64>,
    },
    /// Stage the local groups on a fresh peer initialized with --restore-manifest.
    Restore {
        #[arg(long, required = true)]
        from: Vec<PathBuf>,
    },
    /// Compute SHA-256 row digests per authorized group for replica comparison.
    Checksums {
        table: String,
        #[arg(long)]
        group: Vec<u64>,
    },
    /// Persist an applied checkpoint and compact each local group's log.
    Checkpoint,
    /// Request a leadership transfer to another voter.
    Transfer {
        #[arg(long)]
        group: u64,
        #[arg(long)]
        to: u64,
    },
    /// Measure acknowledged writes over HTTPS into the kv table.
    Bench(bench::Options),
}
fn input(value: Option<String>) -> Result<String> {
    if let Some(text) = value {
        return Ok(text);
    }
    let mut text = String::new();
    io::stdin()
        .take(atoll::schema::MAX_COMMAND as u64 + 1)
        .read_to_string(&mut text)?;
    ensure!(text.len() <= atoll::schema::MAX_COMMAND, "input too large");
    Ok(text)
}
async fn signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("register SIGTERM");
        tokio::select! {_=term.recv()=>{},_=tokio::signal::ctrl_c()=>{}}
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
fn client(home: &Path, admin: bool) -> Result<Client> {
    let n = Node::load(home)?;
    let credentials =
        Credentials::load(home).context("CLI requires the client.toml for this peer")?;
    Client::new(
        &format!("https://{}", n.me().endpoint(n.me().api)),
        if admin {
            credentials.admin
        } else {
            credentials.writer
        },
        &fs::read(home.join("ca.pem"))?,
    )
}
// A consumer such as head may finish before us. Only handle EPIPE here,
// never on a network request where the commit outcome can be unknown.
fn output(mut text: String) -> io::Result<bool> {
    text.push('\n');
    match io::stdout().write_all(text.as_bytes()) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e),
    }
}
fn print(data: impl serde::Serialize) -> Result<()> {
    output(serde_json::to_string_pretty(&data)?)?;
    Ok(())
}
#[tokio::main(worker_threads = 4)]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .json()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("atoll=info")),
        )
        .init();
    let Options { home, command } = Options::parse();
    match command {
        Command::Example { peers, port } => {
            output(toml::to_string_pretty(&Topology::local(peers, port)?)?)?;
        }
        Command::Init {
            dir,
            peers,
            port,
            spec,
            restore_manifest,
            bind,
        } => {
            let top = if let Some(path) = spec {
                Topology::load(&path)?
            } else {
                Topology::local(peers, port)?
            };
            let count = top.peers.len();
            atoll::config::provision_with_recovery(&dir, top, bind, &restore_manifest)?;
            output(format!(
                "Provisioned {count} peer(s) in {}. Keep ca.key offline and distribute each node directory separately.",
                dir.display()
            ))?;
        }
        Command::Run { dir, port, bind } => {
            if !dir.try_exists()? || dir.read_dir()?.next().is_none() {
                provision(&dir, Topology::local(1, port)?, bind)?;
            }
            let home = dir.join("node-1");
            let node = Node::load(&home)?;
            ensure!(
                node.topology.peers.len() == 1,
                "use serve with a provisioned multi-peer directory"
            );
            ensure!(
                node.bind == bind && node.me().pg == port,
                "bind address or SQL port changed since bootstrap"
            );
            service::serve(&home, signal()).await?;
        }
        Command::Serve => service::serve(&home, signal()).await?,
        Command::Tls { command } => {
            match command {
                Certificates::Issue { dir } => identity::issue(&home, &dir)?,
                Certificates::Prepare { bundle } => {
                    identity::install(&home, Some((&bundle, Phase::Prepare)))?
                }
                Certificates::Activate { bundle } => {
                    identity::install(&home, Some((&bundle, Phase::Activate)))?
                }
                Certificates::Finalize { bundle } => {
                    identity::install(&home, Some((&bundle, Phase::Finalize)))?
                }
                Certificates::Resume => identity::install(&home, None)?,
            }
            output(format!(
                "TLS operation complete for peer {}",
                Node::load(&home)?.node
            ))?;
        }
        Command::Credential { role } => {
            let c = Credentials::load(&home)?;
            let value = match role {
                Credential::Reader => c.reader,
                Credential::Writer => c.writer,
                Credential::Admin => c.admin,
                Credential::Metrics => c.metrics,
                Credential::PgWriter => c.pg_password,
                Credential::PgReader => c.pg_reader_password,
            };
            ensure!(
                value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit()),
                "invalid credential format"
            );
            output(value)?;
        }
        Command::RotateCredentials { resume } => {
            atoll::config::rotate_credentials(&home, resume)?;
            output(
                "Replaced local credentials. Distribute the new secrets and restart this peer."
                    .into(),
            )?;
        }
        Command::Status => print(client(&home, false)?.status().await?)?,
        Command::Tables => print(client(&home, false)?.tables().await?)?,
        Command::Sql { sql, params } => print(
            client(&home, false)?
                .sql(&input(sql)?, &serde_json::from_str::<Vec<_>>(&params)?)
                .await?,
        )?,
        Command::Write {
            table,
            rows,
            mode,
            request_id,
        } => {
            let value = serde_json::from_str::<Value>(&input(rows)?)?;
            let rows = match value {
                Value::Array(rows) => rows,
                v => vec![v],
            };
            let mode = match mode {
                WriteMode::Insert => Mode::Insert,
                WriteMode::Upsert => Mode::Upsert,
                WriteMode::Update => Mode::Update,
                WriteMode::Delete => Mode::Delete,
            };
            print(
                client(&home, false)?
                    .write_with_id(&table, mode, &rows, request_id.unwrap_or_else(Uuid::new_v4))
                    .await?,
            )?;
        }
        Command::Scan {
            table,
            filter,
            limit,
        } => print(
            client(&home, false)?
                .scan::<Value>(&table, serde_json::from_str(&filter)?, limit)
                .await?,
        )?,
        Command::Watch {
            table,
            filter,
            cursor,
            snapshot,
        } => {
            let mut changes = client(&home, false)?
                .changes_where(
                    &table,
                    serde_json::from_str(&filter)?,
                    cursor.as_deref(),
                    snapshot,
                )
                .await?;
            while let Some(event) = changes.next().await {
                if !output(serde_json::to_string(&event?)?)? {
                    break;
                }
            }
        }
        Command::Backup { group } => print(client(&home, true)?.backup(&group).await?)?,
        Command::Restore { from } => {
            let staged = atoll::engine::backup::stage(&Node::load(&home)?, &from)?;
            print(serde_json::json!({"groups":staged}))?;
        }
        Command::Checksums { table, group } => {
            print(client(&home, true)?.checksums(&table, &group).await?)?
        }
        Command::Checkpoint => print(client(&home, true)?.checkpoint().await?)?,
        Command::Transfer { group, to } => print(client(&home, true)?.transfer(group, to).await?)?,
        Command::Bench(options) => bench::run(&home, options).await?,
    }
    Ok(())
}
