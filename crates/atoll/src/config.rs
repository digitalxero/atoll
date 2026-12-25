//! Bootstrap and immutable cluster topology. Every voter checks the same layout digest.
pub mod identity;
mod rotation;
use crate::{
    error::{Fault, Result as DbResult},
    schema::{Column, Exclusion, Kind, Row, Table},
};
use anyhow::{Context, Result, ensure};
use pgwire::api::auth::sasl::scram::{ScramSecret, gen_salted_password};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
pub use rotation::rotate_credentials;
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::WebPkiClientVerifier,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Write,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
};
use subtle::ConstantTimeEq;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

pub type GroupId = u64;
pub const FORMAT: u16 = 1;
pub const SCRAM_ROUNDS: usize = 32768;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Peer {
    pub id: u64,
    pub name: String,
    pub provider: String,
    pub region: String,
    pub host: String,
    pub api: u16,
    pub pg: u16,
    pub raft: u16,
    /// Accepted TCP source networks for HTTPS and PostgreSQL. With placement
    /// restrictions an omitted list only accepts loopback.
    #[serde(default)]
    pub client_networks: Vec<ipnet::IpNet>,
}
impl Peer {
    pub fn endpoint(&self, port: u16) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, port)
        } else {
            format!("{}:{}", self.host, port)
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Topology {
    pub peers: Vec<Peer>,
    pub tables: Vec<Table>,
}

fn simple_table(name: &str, cols: &[(&str, Kind, bool)], key: &[&str]) -> Table {
    Table {
        name: name.into(),
        columns: cols
            .iter()
            .map(|(name, kind, nullable)| Column {
                name: (*name).into(),
                kind: *kind,
                nullable: *nullable,
                default: None,
            })
            .collect(),
        primary_key: key.iter().map(|s| s.to_string()).collect(),
        exclude: vec![],
        shards: 1,
        shard_by: None,
    }
}
impl Topology {
    pub fn local(count: u16, port: u16) -> Result<Self> {
        ensure!(
            (1..=9).contains(&count)
                && port > 0
                && port as u32 + (count as u32 - 1) * 100 + 18 <= u16::MAX as u32,
            "invalid peer count or port range"
        );
        let locations = [
            ("oregon", "aws", "us-west-2"),
            ("frankfurt", "gcp", "europe-west3"),
            ("tokyo", "azure", "japaneast"),
        ];
        let peers = (0..count)
            .map(|i| {
                let base = port + i * 100;
                let (name, provider, region) = locations
                    .get(usize::from(i))
                    .copied()
                    .unwrap_or(("rack", "private", "local"));
                Peer {
                    id: u64::from(i) + 1,
                    name: if count == 1 {
                        "local".into()
                    } else if i >= 3 {
                        format!("rack{i}")
                    } else {
                        name.into()
                    },
                    provider: if count == 1 { "private" } else { provider }.into(),
                    region: if count == 1 { "local" } else { region }.into(),
                    host: "127.0.0.1".into(),
                    api: base + 11,
                    pg: base,
                    raft: base + 18,
                    client_networks: vec![],
                }
            })
            .collect();
        use Kind::*;
        let mut orders = simple_table(
            "orders",
            &[
                ("customer_id", Text, false),
                ("id", Bigint, false),
                ("market", Text, true),
                ("total", Numeric, true),
                ("status", Text, true),
            ],
            &["customer_id", "id"],
        );
        if count >= 2 {
            orders.exclude.push(Exclusion {
                field: "customer_id".into(),
                equals: "x".into(),
                providers: vec!["aws".into()],
                regions: vec![],
                peers: vec![],
            })
        }
        let mut kv = simple_table(
            "kv",
            &[
                ("bucket", Text, false),
                ("id", Bigint, false),
                ("value", Text, false),
            ],
            &["bucket", "id"],
        );
        kv.shards = count;
        kv.shard_by = Some("bucket".into());
        Ok(Self {
            peers,
            tables: vec![orders, kv],
        })
    }
    pub fn load(path: &Path) -> Result<Self> {
        Ok(toml::from_str(&fs::read_to_string(path)?)?)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    pub id: GroupId,
    pub voters: Vec<u64>,
    pub primary_hint: u64,
}
#[derive(Debug, Clone)]
struct Rule {
    column: usize,
    value: String,
    denied: u64,
}
#[derive(Debug, Clone)]
struct Placement {
    rules: Vec<Rule>,
    shard_by: Option<usize>,
    shards: u16,
    groups: BTreeMap<(u64, u16), GroupId>,
}
#[derive(Debug)]
pub struct Layout {
    pub groups: BTreeMap<GroupId, Group>,
    pub schemas: BTreeMap<String, Arc<Table>>,
    placements: BTreeMap<String, Placement>,
}
fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
impl Layout {
    pub fn build(top: &Topology) -> Result<Self> {
        ensure!(
            !top.peers.is_empty() && top.peers.len() <= 63,
            "clusters require 1..63 peers"
        );
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut endpoints = BTreeSet::new();
        for peer in &top.peers {
            ensure!(
                peer.id != 0 && ids.insert(peer.id) && names.insert(&peer.name),
                "peer names and nonzero IDs must be unique"
            );
            ensure!(
                label(&peer.provider)
                    && label(&peer.region)
                    && label(&peer.name)
                    && (label(&peer.host) || peer.host.parse::<IpAddr>().is_ok()),
                "invalid peer label or hostname"
            );
            ensure!(
                peer.client_networks.len() <= 256
                    && peer.client_networks.iter().all(|net| {
                        net.addr() == net.network() && net.addr() == net.addr().to_canonical()
                    }),
                "client networks must use canonical IPv4 or IPv6 prefixes"
            );
            for port in [peer.api, peer.pg, peer.raft] {
                ensure!(
                    port > 0 && endpoints.insert(peer.endpoint(port)),
                    "invalid or duplicate peer endpoint"
                )
            }
        }
        let mut groups = BTreeMap::new();
        let mut group_ids = BTreeMap::new();
        let mut schemas = BTreeMap::new();
        let mut placements = BTreeMap::new();
        let mut group = |mask: u64, shard: u16| -> Result<u64> {
            if let Some(id) = group_ids.get(&(mask, shard)) {
                return Ok(*id);
            }
            let voters: Vec<_> = top
                .peers
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1u64 << i) == 0)
                .map(|(_, p)| p.id)
                .collect();
            ensure!(
                !voters.is_empty(),
                "the rules leave a possible row without any eligible peer"
            );
            let id = groups.len() as u64 + 1;
            ensure!(id <= 128, "too many distinct replication groups");
            let primary_hint =
                voters[(usize::from(shard) + mask.count_ones() as usize) % voters.len()];
            groups.insert(
                id,
                Group {
                    id,
                    voters,
                    primary_hint,
                },
            );
            group_ids.insert((mask, shard), id);
            Ok(id)
        };
        // The first group stores schemas created over SQL and unrestricted, unstriped rows.
        group(0, 0)?;
        for table in &top.tables {
            table.validate()?;
            ensure!(
                schemas
                    .insert(table.name.clone(), Arc::new(table.clone()))
                    .is_none(),
                "duplicate table"
            );
            let mut rules = Vec::new();
            let mut choices: BTreeMap<usize, BTreeMap<&str, u64>> = BTreeMap::new();
            for x in &table.exclude {
                ensure!(
                    x.providers
                        .iter()
                        .all(|s| top.peers.iter().any(|p| p.provider == *s))
                        && x.regions
                            .iter()
                            .all(|s| top.peers.iter().any(|p| p.region == *s))
                        && x.peers.iter().all(|p| ids.contains(p)),
                    "unknown provider, region or peer in placement"
                );
                let column = table.index(&x.field)?;
                let mut denied = 0;
                for (i, p) in top.peers.iter().enumerate() {
                    if x.providers.contains(&p.provider)
                        || x.regions.contains(&p.region)
                        || x.peers.contains(&p.id)
                    {
                        denied |= 1u64 << i
                    }
                }
                ensure!(denied != 0, "empty exclusion");
                *choices
                    .entry(column)
                    .or_default()
                    .entry(&x.equals)
                    .or_default() |= denied;
                rules.push(Rule {
                    column,
                    value: x.equals.clone(),
                    denied,
                })
            }
            // Contradictory equalities on the same field cannot occur together.
            let mut masks = BTreeSet::from([0u64]);
            for values in choices.values() {
                let old = masks.clone();
                for value in values.values() {
                    masks.extend(old.iter().map(|v| v | value));
                    ensure!(masks.len() <= 128, "too many placement combinations");
                }
            }
            let mut allowed = BTreeMap::new();
            for mask in masks {
                for index in 0..table.shards {
                    allowed.insert((mask, index), group(mask, index)?);
                }
            }
            let shard_by = table
                .shard_by
                .as_deref()
                .map(|c| table.index(c))
                .transpose()?;
            placements.insert(
                table.name.clone(),
                Placement {
                    rules,
                    shard_by,
                    shards: table.shards,
                    groups: allowed,
                },
            );
        }
        if top.tables.iter().any(|t| !t.exclude.is_empty()) {
            let configured = top
                .peers
                .iter()
                .filter(|p| !p.client_networks.is_empty())
                .count();
            ensure!(
                configured == 0 || configured == top.peers.len(),
                "configure client networks on all restricted peers or use local loopback only"
            );
        }
        // A network must not be a shortcut around a row placement. Matching
        // ingress networks are safe only for peers with identical visibility.
        for (index, peer) in top.peers.iter().enumerate() {
            for other in top.peers.iter().skip(index + 1) {
                if groups
                    .values()
                    .any(|g| g.voters.contains(&peer.id) != g.voters.contains(&other.id))
                {
                    ensure!(
                        !peer.client_networks.iter().any(|a| other
                            .client_networks
                            .iter()
                            .any(|b| a.contains(&b.network()) || b.contains(&a.network()))),
                        "client networks overlap across different placements"
                    );
                }
            }
        }
        Ok(Self {
            groups,
            schemas,
            placements,
        })
    }
    pub fn route(&self, table: &str, row: &Row) -> DbResult<GroupId> {
        let Some(plan) = self.placements.get(table) else {
            return Ok(1);
        };
        let cell = |i: usize| {
            row.get(i)
                .and_then(Option::as_deref)
                .ok_or_else(|| Fault::invalid("missing placement key"))
        };
        let mut mask = 0;
        for rule in &plan.rules {
            if cell(rule.column)? == rule.value {
                mask |= rule.denied;
            }
        }
        let stripe = match plan.shard_by {
            Some(i) => stripe(cell(i)?, plan.shards),
            None => 0,
        };
        plan.groups
            .get(&(mask, stripe))
            .copied()
            .ok_or_else(Fault::forbidden)
    }
    pub fn for_table(&self, table: &str) -> Vec<GroupId> {
        self.placements
            .get(table)
            .map(|p| p.groups.values().copied().collect())
            .unwrap_or_else(|| vec![1])
    }
}
/// Stable partition function. This is a routing hash, never an identity or credential.
pub fn stripe(value: &str, count: u16) -> u16 {
    let hash = value.as_bytes().iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    });
    (hash % u64::from(count)) as u16
}

#[derive(Clone, Copy, PartialOrd, Ord, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Metrics,
    Reader,
    Writer,
    Admin,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Verifier {
    pub salt: String,
    pub stored: String,
    pub server: String,
}
impl Verifier {
    fn new(password: &str) -> Result<Self> {
        Self::with_salt(password, Uuid::new_v4().as_bytes().to_vec())
    }
    fn with_salt(password: &str, salt: Vec<u8>) -> Result<Self> {
        let data = gen_salted_password(password, &salt, SCRAM_ROUNDS)?;
        let ScramSecret::Verifier {
            salt,
            stored_key,
            server_key,
            ..
        } = ScramSecret::verifier_from_salted_password(salt, data, SCRAM_ROUNDS)
        else {
            unreachable!()
        };
        Ok(Self {
            salt: hex::encode(salt),
            stored: hex::encode(stored_key),
            server: hex::encode(server_key),
        })
    }
    pub fn material(&self) -> Result<ScramSecret> {
        let (salt, stored_key, server_key) = (
            hex::decode(&self.salt)?,
            hex::decode(&self.stored)?,
            hex::decode(&self.server)?,
        );
        ensure!(
            salt.len() >= 16 && stored_key.len() == 32 && server_key.len() == 32,
            "malformed SCRAM verifier"
        );
        Ok(ScramSecret::Verifier {
            salt,
            iterations: SCRAM_ROUNDS,
            stored_key,
            server_key,
        })
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    pub reader: String,
    pub writer: String,
    pub admin: String,
    pub metrics: String,
    pub pg_password: String,
    pub pg_reader_password: String,
}
fn random_secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}
impl Credentials {
    pub fn load(home: &Path) -> Result<Self> {
        rotation::settled(home)?;
        // A TOML parse error can include the source line and its secret.
        toml::from_str(&fs::read_to_string(home.join("client.toml"))?)
            .map_err(|_| anyhow::anyhow!("invalid client.toml"))
    }
    fn generate() -> Self {
        Self {
            reader: random_secret(),
            writer: random_secret(),
            admin: random_secret(),
            metrics: random_secret(),
            pg_password: random_secret(),
            pg_reader_password: random_secret(),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    reader: String,
    writer: String,
    admin: String,
    metrics: String,
    pub atoll: Verifier,
    pub reader_sql: Verifier,
}
impl Access {
    pub fn role(&self, token: &str) -> Option<Role> {
        if token.len() != 64 {
            return None;
        }
        let digest = hash(token.as_bytes());
        [
            (Role::Reader, &self.reader),
            (Role::Writer, &self.writer),
            (Role::Admin, &self.admin),
            (Role::Metrics, &self.metrics),
        ]
        .into_iter()
        .find_map(|(role, s)| bool::from(s.as_bytes().ct_eq(digest.as_bytes())).then_some(role))
    }
    fn new(c: &Credentials) -> Result<Self> {
        Ok(Self {
            reader: hash(c.reader.as_bytes()),
            writer: hash(c.writer.as_bytes()),
            admin: hash(c.admin.as_bytes()),
            metrics: hash(c.metrics.as_bytes()),
            atoll: Verifier::new(&c.pg_password)?,
            reader_sql: Verifier::new(&c.pg_reader_password)?,
        })
    }
}
pub fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub cluster: Uuid,
    pub node: u64,
    pub bind: IpAddr,
    pub topology: Topology,
    pub access: Access,
    pub pins: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rollover: Option<identity::Rollover>,
    #[serde(default)]
    pub restore: BTreeMap<String, String>,
    #[serde(default = "default_checkpoint")]
    pub checkpoint_bytes: u64,
    #[serde(default = "default_timeout")]
    pub request_timeout_ms: u64,
    #[serde(default = "default_connections")]
    pub max_connections: usize,
    #[serde(default = "default_tick")]
    pub tick_ms: u64,
    #[serde(skip)]
    pub home: PathBuf,
}
fn default_checkpoint() -> u64 {
    128 * 1024 * 1024
}
fn default_timeout() -> u64 {
    10000
}
fn default_connections() -> usize {
    512
}
fn default_tick() -> u64 {
    100
}
impl Node {
    pub fn load(home: &Path) -> Result<Self> {
        let home = home.canonicalize()?;
        rotation::settled(&home)?;
        identity::settled(&home)?;
        let mut n: Self =
            toml::from_str(&fs::read_to_string(home.join("node.toml")).context("read node.toml")?)
                .context("invalid node configuration")?;
        n.home = home;
        n.validate()?;
        Ok(n)
    }
    pub fn peer(&self, id: u64) -> Option<&Peer> {
        self.topology.peers.iter().find(|p| p.id == id)
    }
    pub fn me(&self) -> &Peer {
        self.peer(self.node).expect("verified local peer")
    }
    pub fn listen(&self, port: u16) -> SocketAddr {
        SocketAddr::new(self.bind, port)
    }
    pub fn accepts_client(&self, addr: IpAddr) -> bool {
        let addr = addr.to_canonical();
        let networks = &self.me().client_networks;
        if networks.is_empty() {
            return addr.is_loopback() || self.topology.tables.iter().all(|t| t.exclude.is_empty());
        }
        networks.iter().any(|network| network.contains(&addr))
    }
    pub fn fingerprint(&self) -> [u8; 32] {
        let content = postcard::to_stdvec(&(FORMAT, self.cluster, &self.topology, &self.restore))
            .expect("serializable topology");
        Sha256::digest(content).into()
    }
    pub fn pinned(&self, id: u64, cert: &CertificateDer<'_>) -> bool {
        let digest = hash(cert.as_ref());
        let key = id.to_string();
        self.pins.get(&key) == Some(&digest)
            || self
                .rollover
                .as_ref()
                .is_some_and(|r| r.alternate.get(&key) == Some(&digest))
    }
    fn validate(&self) -> Result<()> {
        let layout = Layout::build(&self.topology)?;
        ensure!(
            self.restore.is_empty()
                || self.restore.len() == layout.groups.len()
                    && layout.groups.keys().all(|id| {
                        self.restore.get(&id.to_string()).is_some_and(|s| {
                            s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
                        })
                    }),
            "invalid recovery plan"
        );
        ensure!(
            self.peer(self.node).is_some() && !self.cluster.is_nil(),
            "node must belong to the cluster"
        );
        ensure!(
            (10..=5000).contains(&self.tick_ms)
                && (1..=65536).contains(&self.max_connections)
                && (100..=120000).contains(&self.request_timeout_ms)
                && self.checkpoint_bytes >= 4096,
            "invalid node limits"
        );
        let mut pins = BTreeSet::new();
        for p in &self.topology.peers {
            let pin = self
                .pins
                .get(&p.id.to_string())
                .context("missing certificate pin")?;
            ensure!(
                hex::decode(pin)?.len() == 32 && pins.insert(pin),
                "invalid or duplicate certificate pin"
            )
        }
        ensure!(
            self.pins.len() == self.topology.peers.len(),
            "unexpected certificate pin"
        );
        if let Some(window) = &self.rollover {
            window.validate(self)?;
        }
        self.access.atoll.material()?;
        self.access.reader_sql.material()?;
        let mut tokens = BTreeSet::new();
        for digest in [
            &self.access.reader,
            &self.access.writer,
            &self.access.admin,
            &self.access.metrics,
        ] {
            ensure!(
                hex::decode(digest)?.len() == 32 && tokens.insert(digest),
                "invalid or duplicate API credential"
            )
        }
        Ok(())
    }
}

pub struct Tls {
    pub client_api: Arc<ServerConfig>,
    pub postgres: Arc<ServerConfig>,
    pub incoming: Arc<ServerConfig>,
    pub outgoing: Arc<ClientConfig>,
    pub cert: Vec<u8>,
}
pub fn install_tls() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}
impl Tls {
    pub fn load(node: &Node) -> Result<Self> {
        Self::build(
            node,
            fs::read(node.home.join("node.pem"))?,
            &fs::read(node.home.join("node.key"))?,
            &fs::read(node.home.join("ca.pem"))?,
        )
    }
    fn build(node: &Node, pem: Vec<u8>, private: &[u8], trust: &[u8]) -> Result<Self> {
        install_tls();
        if let Some(window) = &node.rollover {
            ensure!(hash(trust) == window.trust, "unexpected TLS overlap roots");
        }
        let certs = CertificateDer::pem_slice_iter(&pem).collect::<Result<Vec<_>, _>>()?;
        ensure!(
            certs
                .first()
                .is_some_and(|c| node.pins.get(&node.node.to_string()) == Some(&hash(c.as_ref()))),
            "certificate is not pinned to this node"
        );
        let key = PrivateKeyDer::from_pem_slice(private)?;
        let mut roots = RootCertStore::empty();
        for cert in CertificateDer::pem_slice_iter(trust) {
            roots.add(cert?)?;
        }
        let roots = Arc::new(roots);
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut api = ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(certs.clone(), key.clone_key())?;
        let mut pg = api.clone();
        api.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        pg.alpn_protocols = vec![b"postgresql".to_vec()];
        let mut incoming = ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()?
            .with_client_cert_verifier(
                WebPkiClientVerifier::builder_with_provider(roots.clone(), provider.clone())
                    .build()?,
            )
            .with_single_cert(certs.clone(), key.clone_key())?;
        let mut outgoing = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_client_auth_cert(certs, key)?;
        incoming.alpn_protocols = vec![b"atoll-raft/1".to_vec()];
        outgoing.alpn_protocols = incoming.alpn_protocols.clone();
        Ok(Self {
            client_api: Arc::new(api),
            postgres: Arc::new(pg),
            incoming: Arc::new(incoming),
            outgoing: Arc::new(outgoing),
            cert: pem,
        })
    }
}
pub fn write_private(path: &Path, content: impl AsRef<[u8]>) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(path)
        .with_context(|| format!("create {}", path.display()))?;
    f.write_all(content.as_ref())?;
    f.sync_all()?;
    Ok(())
}
pub(crate) fn make_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}
fn issue(dir: &Path, cluster: Uuid, top: &Topology) -> Result<BTreeMap<String, String>> {
    let mut ca = CertificateParams::new(Vec::new())?;
    ca.distinguished_name
        .push(DnType::CommonName, format!("Atoll {cluster}"));
    ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    ca.not_before = OffsetDateTime::now_utc() - Duration::days(1);
    ca.not_after = OffsetDateTime::now_utc() + Duration::days(3650);
    let ca_key = KeyPair::generate()?;
    let ca_cert = ca.self_signed(&ca_key)?;
    write_private(&dir.join("ca.key"), ca_key.serialize_pem())?;
    write_private(&dir.join("ca.pem"), ca_cert.pem())?;
    let issuer = Issuer::new(ca, ca_key);
    let mut pins = BTreeMap::new();
    for p in &top.peers {
        let home = dir.join(format!("node-{}", p.id));
        make_dir(&home)?;
        let mut sans = vec![p.host.clone()];
        if p.host == "127.0.0.1" {
            sans.push("localhost".into())
        }
        let mut params = CertificateParams::new(sans)?;
        params
            .distinguished_name
            .push(DnType::CommonName, p.name.clone());
        params.use_authority_key_identifier_extension = true;
        params.key_usages.push(KeyUsagePurpose::DigitalSignature);
        params.extended_key_usages = vec![
            ExtendedKeyUsagePurpose::ServerAuth,
            ExtendedKeyUsagePurpose::ClientAuth,
        ];
        params.not_before = OffsetDateTime::now_utc() - Duration::days(1);
        params.not_after = OffsetDateTime::now_utc() + Duration::days(365);
        let kp = KeyPair::generate()?;
        let cert = params.signed_by(&kp, &issuer)?;
        pins.insert(p.id.to_string(), hash(cert.der()));
        write_private(&home.join("node.key"), kp.serialize_pem())?;
        write_private(&home.join("node.pem"), cert.pem())?;
        write_private(&home.join("ca.pem"), ca_cert.pem())?;
    }
    Ok(pins)
}

pub fn provision(dir: &Path, top: Topology, bind: IpAddr) -> Result<()> {
    provision_with_recovery(dir, top, bind, &[])
}
pub fn provision_with_recovery(
    dir: &Path,
    top: Topology,
    bind: IpAddr,
    manifests: &[PathBuf],
) -> Result<()> {
    install_tls();
    let restore = crate::engine::backup::recovery_plan(&top, manifests)?;
    if !dir.exists() {
        make_dir(dir)?;
    }
    ensure!(
        dir.read_dir()?.next().is_none(),
        "bootstrap directory must be empty"
    );
    let cluster = Uuid::new_v4();
    write_private(&dir.join("topology.toml"), toml::to_string_pretty(&top)?)?;
    let pins = issue(dir, cluster, &top)?;
    for peer in &top.peers {
        let home = dir.join(format!("node-{}", peer.id));
        let credentials = Credentials::generate();
        let node = Node {
            node: peer.id,
            bind,
            cluster,
            topology: top.clone(),
            access: Access::new(&credentials)?,
            pins: pins.clone(),
            rollover: None,
            restore: restore.clone(),
            checkpoint_bytes: default_checkpoint(),
            request_timeout_ms: default_timeout(),
            max_connections: default_connections(),
            tick_ms: default_tick(),
            home: home.clone(),
        };
        node.validate()?;
        Tls::load(&node)?;
        write_private(&home.join("client.toml"), toml::to_string(&credentials)?)?;
        write_private(&home.join("node.toml"), toml::to_string_pretty(&node)?)?;
        write_private(&home.join("bootstrap"), hex::encode(node.fingerprint()))?;
        fs::File::open(&home)?.sync_all()?;
    }
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn topology_covers_each_combination_without_crossing_boundaries() {
        let mut top = Topology::local(3, 7432).unwrap();
        let layout = Layout::build(&top).unwrap();
        let schema = &layout.schemas["orders"];
        let row = schema
            .json_row(&serde_json::json!({"customer_id":"x","id":"001"}), false)
            .unwrap();
        assert_eq!(row[1].as_deref(), Some("1"));
        let group = layout.route("orders", &row).unwrap();
        assert_eq!(layout.groups[&group].voters, vec![2, 3]);
        let mut other = top.tables[0].exclude[0].clone();
        other.providers = vec!["gcp".into(), "azure".into()];
        other.equals = "y".into();
        top.tables[0].exclude.push(other);
        assert!(Layout::build(&top).is_ok());
        top.tables[0].exclude[1].equals = "x".into();
        assert!(Layout::build(&top).is_err());
        top.tables[0].exclude[1].field = "status".into();
        assert!(Layout::build(&top).is_err());
    }
    #[test]
    fn network_sources_follow_visibility() {
        let mut top = Topology::local(3, 7432).unwrap();
        top.peers[0].client_networks = vec!["10.1.0.0/16".parse().unwrap()];
        assert!(Layout::build(&top).is_err());
        top.peers[1].client_networks = vec!["10.1.2.0/24".parse().unwrap()];
        top.peers[2].client_networks = vec!["10.2.0.0/16".parse().unwrap()];
        assert!(Layout::build(&top).is_err());
        top.peers[1].client_networks = vec!["10.2.2.0/24".parse().unwrap()];
        Layout::build(&top).unwrap();
    }
    #[test]
    fn credentials_are_local_and_bootstrap_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let top = Topology::local(2, 7432).unwrap();
        let bind = "127.0.0.1".parse().unwrap();
        provision(dir.path(), top.clone(), bind).unwrap();
        let a = Node::load(&dir.path().join("node-1")).unwrap();
        let b = Node::load(&dir.path().join("node-2")).unwrap();
        assert_eq!(a.fingerprint(), b.fingerprint());
        let auth = Credentials::load(&a.home).unwrap();
        assert_eq!(a.access.role(&auth.reader), Some(Role::Reader));
        assert_eq!(b.access.role(&auth.reader), None);
        assert!(provision(dir.path(), top, bind).is_err());
    }
}
