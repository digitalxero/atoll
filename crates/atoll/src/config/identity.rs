//! Replace a cluster CA and all pinned mTLS identities in three rolling
//! passes. Only the active peer's private key is required during installation.
use super::{Node, Tls, hash, install_tls, make_dir, rotation, write_private};
use anyhow::{Context, Result, ensure};
use rustls::{
    RootCertStore,
    client::{WebPkiServerVerifier, danger::ServerCertVerifier},
    pki_types::{CertificateDer, ServerName, UnixTime, pem::PemObject},
    server::WebPkiClientVerifier,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    net::TcpListener,
    path::Path,
    sync::Arc,
};
use uuid::Uuid;

type Pins = BTreeMap<String, String>;
const PENDING: &str = ".identity.pending";
const FILES: [&str; 4] = ["ca.pem", "node.key", "node.pem", "node.toml"];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rollover {
    active: bool,
    pub(super) alternate: Pins,
    pub(super) trust: String,
    next_root: String,
}

impl Rollover {
    pub(super) fn validate(&self, node: &Node) -> Result<()> {
        let mut pins = node.pins.values().collect::<BTreeSet<_>>();
        ensure!(
            self.alternate.keys().eq(node.pins.keys())
                && hex::decode(&self.trust)?.len() == 32
                && hex::decode(&self.next_root)?.len() == 32,
            "invalid TLS rotation plan"
        );
        for pin in self.alternate.values() {
            ensure!(
                hex::decode(pin)?.len() == 32 && pins.insert(pin),
                "overlapping or invalid TLS identity"
            );
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    topology: String,
    peer: u64,
    previous: Pins,
    next: Pins,
    root: String,
}
#[derive(Clone, Copy)]
pub enum Phase {
    Prepare,
    Activate,
    Finalize,
}

pub(super) fn settled(home: &Path) -> Result<()> {
    ensure!(
        !home.join(PENDING).try_exists()?,
        "interrupted TLS update. Run tls resume before starting the peer"
    );
    Ok(())
}

impl Node {
    pub fn tls_phase(&self) -> &'static str {
        match self.rollover.as_ref() {
            None => "steady",
            Some(plan) if plan.active => "activated",
            Some(_) => "prepared",
        }
    }
}

pub fn issue(home: &Path, destination: &Path) -> Result<()> {
    install_tls();
    let node = Node::load(home)?;
    ensure!(
        node.rollover.is_none(),
        "complete the previous TLS update first"
    );
    let ca = fs::read(home.join("ca.pem"))?;
    make_dir(destination)?;
    let pins = super::issue(destination, node.cluster, &node.topology)?;
    let root = fs::read(destination.join("ca.pem"))?;
    let trust = [ca, root.clone()].concat();
    write_private(&destination.join("trust.pem"), trust)?;
    for peer in &node.topology.peers {
        let bundle = destination.join(format!("node-{}", peer.id));
        let identity = Identity {
            topology: hex::encode(node.fingerprint()),
            peer: peer.id,
            previous: node.pins.clone(),
            next: pins.clone(),
            root: hash(&root),
        };
        write_private(&bundle.join("identity.toml"), toml::to_string(&identity)?)?;
        fs::File::open(bundle)?.sync_all()?;
    }
    fs::File::open(destination)?.sync_all()?;
    Ok(())
}

fn verify_leaf(node: &Node, roots: &[u8], pem: &[u8]) -> Result<()> {
    install_tls();
    let mut trust = RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(roots) {
        trust.add(cert?)?;
    }
    ensure!(trust.len() == 1, "expected a single replacement CA");
    let certs = CertificateDer::pem_slice_iter(pem).collect::<Result<Vec<_>, _>>()?;
    ensure!(certs.len() == 1, "expected a single leaf certificate");
    let roots = Arc::new(trust);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    WebPkiServerVerifier::builder_with_provider(roots.clone(), provider.clone())
        .build()?
        .verify_server_cert(
            &certs[0],
            &[],
            &ServerName::try_from(node.me().host.as_str())?,
            &[],
            UnixTime::now(),
        )?;
    WebPkiClientVerifier::builder_with_provider(roots, provider)
        .build()?
        .verify_client_cert(&certs[0], &[], UnixTime::now())?;
    Ok(())
}

fn prepare(home: &Path, bundle: &Path, phase: Phase) -> Result<()> {
    let mut node = Node::load(home)?;
    let identity: Identity = toml::from_str(&fs::read_to_string(bundle.join("identity.toml"))?)?;
    ensure!(
        identity.peer == node.node && identity.topology == hex::encode(node.fingerprint()),
        "TLS bundle belongs to a different peer or cluster"
    );
    let root = fs::read(bundle.join("ca.pem"))?;
    let new_pem = fs::read(bundle.join("node.pem"))?;
    let new_key = fs::read(bundle.join("node.key"))?;
    ensure!(
        identity.root == hash(&root),
        "replacement CA differs from the plan"
    );
    let mut trust = fs::read(home.join("ca.pem"))?;
    let mut pem = fs::read(home.join("node.pem"))?;
    let mut key = fs::read(home.join("node.key"))?;
    // Check the replacement identity and its private key even in the first
    // pass. No other voter should trust an unusable identity.
    verify_leaf(&node, &root, &new_pem)?;
    let mut replacement: Node = toml::from_str(&fs::read_to_string(home.join("node.toml"))?)?;
    replacement.pins = identity.next.clone();
    replacement.rollover = None;
    replacement.validate()?;
    Tls::build(&replacement, new_pem.clone(), &new_key, &root)?;
    match phase {
        Phase::Prepare => {
            ensure!(
                node.rollover.is_none() && node.pins == identity.previous,
                "stale or already prepared TLS update"
            );
            ensure!(trust != root, "replacement requires a fresh CA");
            trust.extend_from_slice(&root);
            node.rollover = Some(Rollover {
                active: false,
                alternate: identity.next,
                trust: hash(&trust),
                next_root: identity.root,
            });
        }
        Phase::Activate => {
            let plan = node.rollover.as_mut().context("first prepare every peer")?;
            ensure!(
                !plan.active
                    && plan.next_root == identity.root
                    && plan.alternate == identity.next
                    && node.pins == identity.previous
                    && plan.trust == hash(&trust),
                "not the prepared TLS update"
            );
            std::mem::swap(&mut node.pins, &mut plan.alternate);
            plan.active = true;
            pem = new_pem;
            key = new_key;
        }
        Phase::Finalize => {
            let plan = node.rollover.take().context("first activate every peer")?;
            ensure!(
                plan.active
                    && plan.next_root == identity.root
                    && plan.alternate == identity.previous
                    && node.pins == identity.next
                    && plan.trust == hash(&trust)
                    && pem == new_pem
                    && key == new_key,
                "not the active TLS update"
            );
            trust = root;
        }
    }
    node.validate()?;
    Tls::build(&node, pem.clone(), &key, &trust)?;
    let stage = home.join(format!(".identity.{}", Uuid::new_v4()));
    make_dir(&stage)?;
    let result = (|| -> Result<()> {
        write_private(&stage.join("node.toml"), toml::to_string_pretty(&node)?)?;
        write_private(&stage.join("node.pem"), pem)?;
        write_private(&stage.join("node.key"), key)?;
        write_private(&stage.join("ca.pem"), trust)?;
        fs::File::open(&stage)?.sync_all()?;
        fs::rename(&stage, home.join(PENDING))?;
        fs::File::open(home)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() && stage.is_dir() {
        fs::remove_dir_all(stage)?;
    }
    result
}

fn finish(home: &Path) -> Result<()> {
    let pending = home.join(PENDING);
    ensure!(pending.is_dir(), "no pending TLS update");
    let target = |name: &str| -> Result<_> {
        let staged = pending.join(name);
        Ok(if staged.try_exists()? {
            staged
        } else {
            home.join(name)
        })
    };
    let current: Node = toml::from_str(&fs::read_to_string(home.join("node.toml"))?)?;
    let next: Node = toml::from_str(&fs::read_to_string(target("node.toml")?)?)?;
    next.validate()?;
    ensure!(
        current.node == next.node
            && current.fingerprint() == next.fingerprint()
            && toml::to_string(&current.access)? == toml::to_string(&next.access)?,
        "pending TLS update has the wrong identity or credentials"
    );
    Tls::build(
        &next,
        fs::read(target("node.pem")?)?,
        &fs::read(target("node.key")?)?,
        &fs::read(target("ca.pem")?)?,
    )?;
    for name in FILES {
        if pending.join(name).try_exists()? {
            fs::rename(pending.join(name), home.join(name))?;
            fs::File::open(home)?.sync_all()?;
            fs::File::open(&pending)?.sync_all()?;
        }
    }
    fs::remove_dir(pending)?;
    fs::File::open(home)?.sync_all()?;
    Ok(())
}

/// Hold the listener during the file replacement. A running server must
/// release the socket first, and cannot reacquire it mid-installation.
pub(super) fn offline(home: &Path) -> Result<TcpListener> {
    let node: Node = toml::from_str(&fs::read_to_string(home.join("node.toml"))?)?;
    node.validate()?;
    TcpListener::bind(node.listen(node.me().api))
        .context("stop this peer before changing its credentials or TLS identity")
}

pub fn install(home: &Path, update: Option<(&Path, Phase)>) -> Result<()> {
    let home = home.canonicalize()?;
    rotation::settled(&home)?;
    let _listener = offline(&home)?;
    if let Some((bundle, phase)) = update {
        prepare(&home, bundle, phase)?;
    }
    finish(&home)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Topology, provision};

    #[test]
    fn resume_after_each_interrupted_file_replacement() {
        for n in 0..=FILES.len() {
            let tmp = tempfile::tempdir().unwrap();
            let cluster = tmp.path().join("cluster");
            let dir = tmp.path().join("certs");
            provision(
                &cluster,
                Topology::local(1, 7432).unwrap(),
                "127.0.0.1".parse().unwrap(),
            )
            .unwrap();
            let home = cluster.join("node-1");
            let bundle = dir.join("node-1");
            issue(&home, &dir).unwrap();
            let before = Node::load(&home).unwrap();
            let old = CertificateDer::from_pem_file(home.join("node.pem")).unwrap();
            let new = CertificateDer::from_pem_file(bundle.join("node.pem")).unwrap();
            assert!(before.pinned(1, &old));
            assert!(!before.pinned(1, &new));
            for phase in [Phase::Prepare, Phase::Activate, Phase::Finalize] {
                prepare(&home, &bundle, phase).unwrap();
                for name in FILES.iter().take(n) {
                    fs::rename(home.join(PENDING).join(name), home.join(name)).unwrap();
                }
                assert!(Node::load(&home).is_err());
                finish(&home).unwrap();
                let next = Node::load(&home).unwrap();
                Tls::load(&next).unwrap();
                assert_eq!(next.pinned(1, &old), !matches!(phase, Phase::Finalize));
                assert!(next.pinned(1, &new));
                assert_eq!(before.fingerprint(), next.fingerprint());
            }
            assert_ne!(Node::load(&home).unwrap().pins, before.pins);
        }
    }
}
