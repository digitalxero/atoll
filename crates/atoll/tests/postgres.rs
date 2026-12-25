#![forbid(unsafe_code)]
use atoll::{
    config::{Credentials, Topology, provision},
    service,
    sql::Session,
};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};
use std::{net::TcpListener, path::Path, time::Duration};
use tokio::{
    sync::watch,
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_postgres::{
    Client, Config,
    config::{ChannelBinding, SslMode},
    error::SqlState,
};
use tokio_postgres_rustls::MakeRustlsConnect;

async fn connect(port: u16, home: &Path, reader: bool) -> Client {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_file(home.join("ca.pem")).unwrap())
        .unwrap();
    let tls =
        ClientConfig::builder_with_provider(rustls::crypto::aws_lc_rs::default_provider().into())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
    let auth = Credentials::load(home).unwrap();
    let (user, password) = if reader {
        ("reader", auth.pg_reader_password)
    } else {
        ("atoll", auth.pg_password)
    };
    let mut config = Config::new();
    config
        .host("127.0.0.1")
        .port(port)
        .user(user)
        .password(password)
        .dbname("atoll")
        .channel_binding(ChannelBinding::Require)
        .ssl_mode(SslMode::Require);
    for _ in 0..100 {
        match config.connect(MakeRustlsConnect::new(tls.clone())).await {
            Ok((client, session)) => {
                tokio::spawn(session);
                return client;
            }
            Err(e) if e.as_db_error().is_some() => panic!("{e:?}"),
            Err(_) => sleep(Duration::from_millis(40)).await,
        }
    }
    panic!("PostgreSQL listener did not start")
}

#[test]
fn query_complexity_has_a_budget_before_binding() {
    for sql in [
        "1+".repeat(500) + "1",
        "(".repeat(500) + "1" + &")".repeat(500),
    ] {
        assert_eq!(
            Session::parse(&format!("SELECT {sql}")).unwrap_err().code,
            "54000"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn prepared_sql_obeys_placement_and_read_only_access() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let dir = tempfile::tempdir().unwrap();
    let mut spec = Topology::local(3, 7432).unwrap();
    let mut sockets = Vec::new();
    for peer in &mut spec.peers {
        for port in [&mut peer.pg, &mut peer.raft, &mut peer.api] {
            let s = TcpListener::bind("127.0.0.1:0").unwrap();
            *port = s.local_addr().unwrap().port();
            sockets.push(s);
        }
    }
    let ports = spec.peers.iter().map(|p| p.pg).collect::<Vec<_>>();
    provision(dir.path(), spec, "127.0.0.1".parse().unwrap()).unwrap();
    let (stop, rx) = watch::channel(false);
    let mut tasks = JoinSet::new();
    let home = |id| dir.path().join(format!("node-{id}"));
    drop(sockets);
    for id in 1..=3 {
        let mut rx = rx.clone();
        let root = home(id);
        tasks.spawn(async move {
            service::serve(&root, async move {
                rx.changed().await.ok();
            })
            .await
        });
    }
    let test = async {
        let aws = connect(ports[0], &home(1), false).await;
        let gcp = connect(ports[1], &home(2), false).await;
        let azure = connect(ports[2], &home(3), true).await;
        loop {
            if gcp.simple_query("SELECT * FROM orders").await.is_ok() {
                break;
            }
            sleep(Duration::from_millis(30)).await;
        }
        let insert = "INSERT INTO orders(customer_id,id,status) VALUES ($1,$2,$3)";
        let row: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&"x", &42_i64, &"東京"];
        let statement = gcp.prepare(insert).await.unwrap();
        assert_eq!(gcp.execute(&statement, row).await.unwrap(), 1);
        let select = "SELECT id,status FROM orders WHERE customer_id=$1";
        let (public, private) =
            tokio::join!(aws.query(select, &[&"x"]), azure.query_one(select, &[&"x"]));
        assert!(public.unwrap().is_empty());
        let private = private.unwrap();
        assert_eq!(private.get::<_, i64>(0), 42);
        assert_eq!(private.get::<_, String>(1), "東京");
        for (peer, state) in [
            (&aws, SqlState::INSUFFICIENT_PRIVILEGE),
            (&azure, SqlState::READ_ONLY_SQL_TRANSACTION),
        ] {
            let err = peer.execute(insert, row).await.unwrap_err();
            assert_eq!(err.code(), Some(&state));
        }
        let err = gcp.execute(&statement, row).await.unwrap_err();
        assert_eq!(err.code(), Some(&SqlState::UNIQUE_VIOLATION));
        assert_eq!(
            aws.execute("DELETE FROM orders WHERE customer_id='x'", &[])
                .await
                .unwrap(),
            0
        );
        let r = gcp
            .query_one("SELECT count(*) FROM orders", &[])
            .await
            .unwrap();
        assert_eq!(r.get::<_, i64>(0), 1);
    };
    timeout(Duration::from_secs(22), test).await.unwrap();
    stop.send_replace(true);
    while let Some(job) = tasks.join_next().await {
        job.unwrap().unwrap();
    }
}
