//! Offline, per-peer credential rotation. Directory publication marks the
//! start of a two-file update. A restart cannot consume a half-updated pair.
use super::{Access, Credentials, Node, make_dir, write_private};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};
use subtle::ConstantTimeEq;
use uuid::Uuid;

const PENDING: &str = ".credentials.pending";

pub(super) fn settled(home: &Path) -> Result<()> {
    ensure!(
        !home.join(PENDING).try_exists()?,
        "credential rotation interrupted. Run rotate-credentials --resume before restarting"
    );
    Ok(())
}

fn prepare(home: &Path) -> Result<()> {
    let mut node = Node::load(home)?;
    let secrets = Credentials::generate();
    node.access = Access::new(&secrets)?;
    node.validate()?;
    let temp = home.join(format!(".credentials.{}", Uuid::new_v4()));
    make_dir(&temp)?;
    let stage = || -> Result<()> {
        write_private(&temp.join("client.toml"), toml::to_string(&secrets)?)?;
        write_private(&temp.join("node.toml"), toml::to_string_pretty(&node)?)?;
        fs::File::open(&temp)?.sync_all()?;
        fs::rename(&temp, home.join(PENDING))?;
        fs::File::open(home)?.sync_all()?;
        Ok(())
    };
    let result = stage();
    if result.is_err() && temp.is_dir() {
        fs::remove_dir_all(temp)?;
    }
    result
}

fn install(home: &Path, name: &str) -> Result<()> {
    let pending = home.join(PENDING);
    let staged = pending.join(name);
    if staged.try_exists()? {
        fs::rename(staged, home.join(name))?;
        fs::File::open(home)?.sync_all()?;
        fs::File::open(pending)?.sync_all()?;
    }
    Ok(())
}

/// Replace all four tokens and both SQL passwords. Only run against a
/// stopped node. No voter identity, placement, certificate or data changes.
pub fn rotate_credentials(home: &Path, resume: bool) -> Result<()> {
    let home = home.canonicalize()?;
    super::identity::settled(&home)?;
    let _listener = super::identity::offline(&home)?;
    if !resume {
        prepare(&home)?;
    }
    let staged = home.join(PENDING);
    ensure!(staged.is_dir(), "no pending credential rotation");
    let load = |path: &Path| -> Result<Node> {
        let node: Node = toml::from_str(&fs::read_to_string(path.join("node.toml"))?)
            .context("invalid node configuration")?;
        node.validate()?;
        Ok(node)
    };
    let current = load(&home)?;
    let next = if staged.join("node.toml").try_exists()? {
        load(&staged)?
    } else {
        load(&home)?
    };
    ensure!(
        current.node == next.node && current.fingerprint() == next.fingerprint(),
        "credential rotation belongs to another peer"
    );
    let client = if staged.join("client.toml").try_exists()? {
        &staged
    } else {
        &home
    };
    let text = fs::read_to_string(client.join("client.toml"))?;
    let credentials: Credentials =
        toml::from_str(&text).map_err(|_| anyhow::anyhow!("invalid staged credentials"))?;
    for (token, role) in [
        (&credentials.reader, super::Role::Reader),
        (&credentials.writer, super::Role::Writer),
        (&credentials.admin, super::Role::Admin),
        (&credentials.metrics, super::Role::Metrics),
    ] {
        ensure!(
            next.access.role(token) == Some(role),
            "staged credentials disagree with verifier"
        );
    }
    for (secret, verifier) in [
        (&credentials.pg_password, &next.access.atoll),
        (&credentials.pg_reader_password, &next.access.reader_sql),
    ] {
        let expected = super::Verifier::with_salt(secret, hex::decode(&verifier.salt)?)?;
        ensure!(
            bool::from(
                expected.stored.as_bytes().ct_eq(verifier.stored.as_bytes())
                    & expected.server.as_bytes().ct_eq(verifier.server.as_bytes())
            ),
            "staged SQL credentials disagree with verifier"
        );
    }
    install(&home, "client.toml")?;
    install(&home, "node.toml")?;
    fs::remove_dir(staged)?;
    fs::File::open(&home)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Role, Topology, provision};

    #[test]
    fn restart_refuses_every_interrupted_activation() {
        let temp = tempfile::tempdir().unwrap();
        let mut top = Topology::local(1, 7432).unwrap();
        top.peers[0].api = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        provision(temp.path(), top, "127.0.0.1".parse().unwrap()).unwrap();
        let home = temp.path().join("node-1");
        let id = Node::load(&home).unwrap().fingerprint();
        for installed in 0..=2 {
            let old = Credentials::load(&home).unwrap();
            prepare(&home).unwrap();
            for name in ["client.toml", "node.toml"].into_iter().take(installed) {
                install(&home, name).unwrap();
            }
            assert!(Node::load(&home).is_err());
            assert!(Credentials::load(&home).is_err());
            assert!(rotate_credentials(&home, false).is_err());
            rotate_credentials(&home, true).unwrap();
            let next = Node::load(&home).unwrap();
            let credentials = Credentials::load(&home).unwrap();
            assert_eq!(next.fingerprint(), id);
            assert_eq!(next.access.role(&old.admin), None);
            assert_eq!(next.access.role(&credentials.admin), Some(Role::Admin));
            assert!(rotate_credentials(&home, true).is_err());
        }
    }
}
