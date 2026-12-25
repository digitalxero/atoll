#![forbid(unsafe_code)]
use atoll::{
    config::{Credentials, Topology, provision},
    service,
};
use atoll_client::{Batch, Client, Kind, Mode, ServerError};
use futures::StreamExt;
use serde_json::{Value, json};
use std::{fs, net::TcpListener, time::Duration};
use tokio::{
    sync::oneshot,
    time::{sleep, timeout},
};
use uuid::Uuid;

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn authorized_streams_resume_after_disconnect() {
    let dir = tempfile::tempdir().unwrap();
    let mut top = Topology::local(1, 7432).unwrap();
    let mut sockets = vec![];
    let p = &mut top.peers[0];
    for port in [&mut p.api, &mut p.pg, &mut p.raft] {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        *port = socket.local_addr().unwrap().port();
        sockets.push(socket);
    }
    let endpoint = format!("https://127.0.0.1:{}", p.api);
    provision(dir.path(), top, "127.0.0.1".parse().unwrap()).unwrap();
    let home = dir.path().join("node-1");
    let auth = Credentials::load(&home).unwrap();
    let ca = fs::read(home.join("ca.pem")).unwrap();
    let writer = Client::new(&endpoint, auth.writer, &ca).unwrap();
    let reader = Client::new(&endpoint, auth.reader, &ca).unwrap();
    let admin = Client::new(&endpoint, auth.admin, &ca).unwrap();
    let telemetry = Client::new(&endpoint, auth.metrics.clone(), &ca).unwrap();
    let invalid = Client::new(&endpoint, "0".repeat(64), &ca).unwrap();
    let (tx, rx) = oneshot::channel();
    drop(sockets);
    let service = tokio::spawn(async move {
        service::serve(&home, async {
            rx.await.ok();
        })
        .await
    });
    let run = async {
        loop {
            if writer.status().await.is_ok_and(|s| s["ready"] == true) {
                break;
            }
            sleep(Duration::from_millis(40)).await;
        }
        let code = |e: anyhow::Error| e.downcast::<ServerError>().unwrap().code;
        assert_eq!(code(invalid.tables().await.unwrap_err()), "28P01");
        assert_eq!(code(telemetry.tables().await.unwrap_err()), "42501");
        assert_eq!(code(writer.checkpoint().await.unwrap_err()), "42501");
        let row = json!({"customer_id":"demo","id":"9223372036854775807","status":"before"});
        let rows = [row.clone()];
        assert_eq!(
            code(
                reader
                    .write("orders", Mode::Insert, &rows)
                    .await
                    .unwrap_err()
            ),
            "42501"
        );
        let id = Uuid::new_v4();
        let first = writer
            .write_with_id("orders", Mode::Insert, &rows, id)
            .await
            .unwrap();
        let mut live = reader.changes("orders", None, true).await.unwrap();
        let initial = live.next().await.unwrap().unwrap();
        assert_eq!(initial.kind, Kind::Snapshot);
        assert_eq!(initial.rows[0]["id"], "9223372036854775807");
        let ready = live.next().await.unwrap().unwrap();
        assert_eq!(ready.kind, Kind::Ready);
        let retry = writer
            .write_with_id("orders", Mode::Insert, &rows, id)
            .await
            .unwrap();
        assert_eq!(first.index, retry.index);
        let mut edited = row;
        edited["status"] = json!("after");
        let tx = writer
            .transaction(
                &[Batch {
                    table: "orders".into(),
                    mode: Mode::Update,
                    rows: vec![edited],
                }],
                Uuid::new_v4(),
                Some(first.index),
            )
            .await
            .unwrap();
        let change = live.next().await.unwrap().unwrap();
        assert_eq!(change.kind, Kind::Change);
        assert_eq!(change.request_id, Some(tx.id));
        assert_eq!(change.changes[0].rows[0]["status"], "after");
        drop(live);
        let mut resume = reader
            .changes("orders", ready.cursor.as_deref(), false)
            .await
            .unwrap();
        assert_eq!(resume.next().await.unwrap().unwrap().index, Some(tx.index));
        assert_eq!(resume.next().await.unwrap().unwrap().kind, Kind::Ready);
        assert!(
            reader
                .changes("kv", change.cursor.as_deref(), false)
                .await
                .is_err()
        );
        let scan = reader
            .scan::<Value>("orders", json!({"customer_id":"demo"}), 10)
            .await
            .unwrap();
        assert_eq!(scan.rows.len(), 1);
        assert!(!scan.truncated);
        admin.checkpoint().await.unwrap();
        let http = reqwest::Client::builder()
            .tls_certs_only([reqwest::Certificate::from_pem(&ca).unwrap()])
            .no_proxy()
            .build()
            .unwrap();
        let text = http
            .get(format!("{endpoint}/metrics"))
            .bearer_auth(auth.metrics)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(text.contains("atoll_rows_written{"));
        assert!(text.contains("atoll_request_duration_seconds_count"));
        assert!(!text.contains("9223372036854775807"));
        assert!(!text.contains("demo"));
    };
    timeout(Duration::from_secs(12), run).await.unwrap();
    tx.send(()).unwrap();
    service.await.unwrap().unwrap();
}
