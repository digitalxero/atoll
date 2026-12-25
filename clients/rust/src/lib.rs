#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]
//! Async native client for Atoll. Supply the CA and bearer token provisioned for
//! one peer. The client never follows redirects or fails over to a different location.
use anyhow::{Context, Result, ensure};
use futures::{Stream, StreamExt};
use reqwest::{RequestBuilder, Response, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{pin::Pin, time::Duration};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(125);
const MAX_EVENT: usize = 64 * 1024 * 1024;
pub type Changes = Pin<Box<dyn Stream<Item = Result<Change>> + Send>>;

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: Url,
    token: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Receipt {
    pub id: Uuid,
    pub group: u64,
    pub index: u64,
    pub affected: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Insert,
    Upsert,
    Update,
    Delete,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Batch<T = Value> {
    pub table: String,
    pub mode: Mode,
    pub rows: Vec<T>,
}
/// One independent operation in a pipeline. Generate its ID before submitting
/// and reuse the same ID and payload for any retry.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Write<T = Value> {
    pub table: String,
    pub mode: Mode,
    pub rows: Vec<T>,
    pub request_id: Uuid,
    pub expect: Option<u64>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Outcome {
    Committed(Receipt),
    Rejected {
        id: Uuid,
        code: String,
        message: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scan<T = Value> {
    pub rows: Vec<T>,
    pub cursor: String,
    pub truncated: bool,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Snapshot,
    Ready,
    Change,
    Reset,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    pub kind: Kind,
    pub table: String,
    pub cursor: Option<String>,
    pub group: Option<u64>,
    pub index: Option<u64>,
    pub request_id: Option<Uuid>,
    #[serde(default)]
    pub changes: Vec<Batch>,
    #[serde(default)]
    pub rows: Vec<Value>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct ServerError {
    pub code: String,
    pub message: String,
}
impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.code, self.message)
    }
}
impl std::error::Error for ServerError {}

async fn checked(res: Response) -> Result<Response> {
    if res.status().is_success() {
        return Ok(res);
    }
    let status = res.status();
    match res.json::<ServerError>().await {
        Ok(error) => Err(error.into()),
        Err(_) => anyhow::bail!("Atoll returned HTTP {status}"),
    }
}
fn identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name
            .bytes()
            .enumerate()
            .all(|(i, c)| c == b'_' || c.is_ascii_lowercase() || i > 0 && c.is_ascii_digit())
}
impl Client {
    pub fn new(endpoint: &str, token: impl Into<String>, ca_pem: &[u8]) -> Result<Self> {
        let base = Url::parse(endpoint)?;
        ensure!(
            base.scheme() == "https"
                && base.host().is_some()
                && base.path() == "/"
                && base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none(),
            "expected an HTTPS origin"
        );
        let token = token.into();
        ensure!(
            token.len() == 64 && token.bytes().all(|x| x.is_ascii_hexdigit()),
            "invalid token"
        );
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let roots = reqwest::Certificate::from_pem_bundle(ca_pem)?;
        ensure!(!roots.is_empty(), "a cluster CA is required");
        let http = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(TIMEOUT)
            .tls_certs_only(roots)
            .user_agent(concat!("atoll-rust/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self { http, base, token })
    }
    fn request(&self, method: reqwest::Method, path: &str) -> RequestBuilder {
        let mut url = self.base.clone();
        url.set_path(path);
        self.http.request(method, url).bearer_auth(&self.token)
    }
    async fn send<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T> {
        Ok(checked(request.timeout(TIMEOUT).send().await?)
            .await?
            .json()
            .await?)
    }
    pub async fn status(&self) -> Result<Value> {
        self.send(self.request(reqwest::Method::GET, "/v1/status"))
            .await
    }
    pub async fn tables(&self) -> Result<Value> {
        self.send(self.request(reqwest::Method::GET, "/v1/tables"))
            .await
    }
    pub async fn sql(&self, sql: &str, params: &[Value]) -> Result<Value> {
        self.send(
            self.request(reqwest::Method::POST, "/v1/sql")
                .json(&json!({"sql":sql,"params":params})),
        )
        .await
    }
    pub async fn scan<T: DeserializeOwned>(
        &self,
        table: &str,
        filter: Value,
        limit: usize,
    ) -> Result<Scan<T>> {
        self.send(
            self.request(reqwest::Method::POST, "/v1/scan")
                .json(&json!({"table":table,"filter":filter,"limit":limit})),
        )
        .await
    }
    pub async fn write<T: Serialize>(
        &self,
        table: &str,
        mode: Mode,
        rows: &[T],
    ) -> Result<Receipt> {
        self.write_with_id(table, mode, rows, Uuid::new_v4()).await
    }
    /// Reuse the same ID and identical content only for retries of the same write.
    pub async fn write_with_id<T: Serialize>(
        &self,
        table: &str,
        mode: Mode,
        rows: &[T],
        id: Uuid,
    ) -> Result<Receipt> {
        #[derive(Serialize)]
        struct Write<'a, T> {
            table: &'a str,
            mode: Mode,
            rows: &'a [T],
            request_id: Uuid,
        }
        self.send(
            self.request(reqwest::Method::POST, "/v1/write")
                .json(&Write {
                    table,
                    mode,
                    rows,
                    request_id: id,
                }),
        )
        .await
    }
    /// Independent, ordered operations. Constraint failures are returned per
    /// write. Validation errors before submission reject the entire request.
    pub async fn pipeline<T: Serialize>(&self, writes: &[Write<T>]) -> Result<Vec<Outcome>> {
        #[derive(Serialize)]
        struct Request<'a, T> {
            writes: &'a [Write<T>],
        }
        #[derive(Deserialize)]
        struct Response {
            results: Vec<Outcome>,
        }
        let response: Response = self
            .send(
                self.request(reqwest::Method::POST, "/v1/pipeline")
                    .json(&Request { writes }),
            )
            .await?;
        ensure!(
            response.results.len() == writes.len(),
            "incomplete pipeline response"
        );
        for (write, result) in writes.iter().zip(&response.results) {
            let id = match result {
                Outcome::Committed(r) => r.id,
                Outcome::Rejected { id, .. } => *id,
            };
            ensure!(id == write.request_id, "mismatched pipeline receipt");
        }
        Ok(response.results)
    }
    /// All batches must belong to one replication group.
    pub async fn transaction<T: Serialize>(
        &self,
        batches: &[Batch<T>],
        id: Uuid,
        expect: Option<u64>,
    ) -> Result<Receipt> {
        #[derive(Serialize)]
        struct Request<'a, T> {
            batches: &'a [Batch<T>],
            request_id: Uuid,
            expect: Option<u64>,
        }
        self.send(
            self.request(reqwest::Method::POST, "/v1/transaction")
                .json(&Request {
                    batches,
                    request_id: id,
                    expect,
                }),
        )
        .await
    }
    /// Export only selected local groups to the peer's private backup directory.
    pub async fn backup(&self, groups: &[u64]) -> Result<Value> {
        self.send(
            self.request(reqwest::Method::POST, "/v1/admin/backup")
                .json(&json!({"groups":groups})),
        )
        .await
    }
    /// Compare the same table at matching revisions on authorized peers.
    pub async fn checksums(&self, table: &str, groups: &[u64]) -> Result<Value> {
        self.send(
            self.request(reqwest::Method::POST, "/v1/admin/checksums")
                .json(&serde_json::json!({"table":table,"groups":groups})),
        )
        .await
    }
    pub async fn checkpoint(&self) -> Result<Value> {
        self.send(self.request(reqwest::Method::POST, "/v1/admin/checkpoint"))
            .await
    }
    pub async fn transfer(&self, group: u64, to: u64) -> Result<Value> {
        self.send(
            self.request(reqwest::Method::POST, "/v1/admin/transfer")
                .json(&json!({"group":group,"to":to})),
        )
        .await
    }
    /// Request a consistent initial snapshot or resume from a previously applied
    /// cursor. On a reset, discard cached rows and open a fresh snapshot.
    pub async fn changes(
        &self,
        table: &str,
        cursor: Option<&str>,
        snapshot: bool,
    ) -> Result<Changes> {
        self.changes_where(table, json!({}), cursor, snapshot).await
    }
    /// Match any subset of the immutable key fields. Resume with the same filter.
    pub async fn changes_where(
        &self,
        table: &str,
        filter: Value,
        cursor: Option<&str>,
        snapshot: bool,
    ) -> Result<Changes> {
        ensure!(identifier(table), "invalid table name");
        ensure!(
            !snapshot || cursor.is_none(),
            "a resumed stream cannot include a snapshot"
        );
        let path = format!("/v1/changes/{table}");
        let request = if filter
            .as_object()
            .context("expected an object filter")?
            .is_empty()
        {
            let mut request = self
                .request(reqwest::Method::GET, &path)
                .query(&[("snapshot", snapshot)]);
            if let Some(cursor) = cursor {
                request = request.query(&[("cursor", cursor)]);
            }
            request
        } else {
            self.request(reqwest::Method::POST, &path)
                .json(&json!({"filter":filter,"snapshot":snapshot,"cursor":cursor}))
        };
        let response = checked(request.send().await?).await?;
        ensure!(
            response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|s| s.starts_with("text/event-stream")),
            "expected a change stream"
        );
        let mut chunks = response.bytes_stream();
        Ok(Box::pin(async_stream::try_stream! {
            let mut line=Vec::new();
            while let Some(next)=chunks.next().await{
                let bytes=next?;
                for fragment in bytes.split_inclusive(|b|*b==b'\n'){
                    if line.len()+fragment.len()>MAX_EVENT{Err(anyhow::anyhow!("oversized event"))?}
                    line.extend_from_slice(fragment);
                    if line.last()==Some(&b'\n'){
                        if let Some(data)=line.strip_prefix(b"data:"){
                            let change:Change=serde_json::from_slice(data).context("invalid change event")?;
                            let reset=change.kind==Kind::Reset;
                            yield change;
                            if reset{return}
                        }
                        line.clear();
                    }
                }
            }
            Err(anyhow::anyhow!("stream disconnected, resume from the last applied cursor"))?;
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_https_token_and_ca() {
        for endpoint in [
            "http://localhost:7443",
            "https://a@localhost",
            "https://localhost/?token=X",
            "https://localhost/secret",
        ] {
            assert!(Client::new(endpoint, "b".repeat(64), &[]).is_err());
        }
        assert!(Client::new("https://localhost:7443", "b".repeat(64), &[]).is_err());
        assert!(identifier("orders1"));
        assert!(!identifier("../admin"));
    }
}
