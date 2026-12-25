//! Point-in-time data per placement. A manifest can travel between operators.
//! The corresponding archives must stay inside their original placement.
use super::{Database, Machine, store::MAX_SNAPSHOT};
use crate::{
    config::{self, FORMAT, GroupId, Layout, Node, Topology, hash, write_private},
    error::{Fault, Result as DbResult},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    format: u16,
    source: Uuid,
    layout: String,
    pub backup: Uuid,
    groups: Vec<Archive>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    group: GroupId,
    revision: u64,
    rows: usize,
    bytes: usize,
    sha256: String,
}
fn placement(top: &Topology) -> Result<String> {
    // Addresses and TLS identities may change during disaster recovery, but
    // never voter IDs, cloud labels, ingress policies, schemas or routing.
    let mut copy = top.clone();
    for p in &mut copy.peers {
        p.host.clear();
        p.api = 0;
        p.pg = 0;
        p.raft = 0;
    }
    Ok(hash(&postcard::to_stdvec(&(FORMAT, copy))?))
}
fn name(group: GroupId) -> String {
    format!("group-{group}.atoll")
}

fn save(dir: &Path, source: Uuid, layout: &str, group: GroupId, image: Machine) -> Result<Archive> {
    let bytes = postcard::to_stdvec(&(FORMAT, source, layout, group, &image))?;
    ensure!(bytes.len() <= MAX_SNAPSHOT, "backup exceeds snapshot limit");
    write_private(&dir.join(name(group)), &bytes)?;
    Ok(Archive {
        group,
        revision: image.revision,
        rows: image.count(),
        bytes: bytes.len(),
        sha256: hash(&bytes),
    })
}

fn disk_error(error: anyhow::Error) -> Fault {
    tracing::error!(%error,"backup failed");
    Fault::new("58030", "could not save backup on this peer")
}
async fn disk<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> DbResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| Fault::internal())?
        .map_err(disk_error)
}
impl Database {
    /// A read barrier for each selected group. These barriers are independent.
    /// The manifest is written last so a failed backup is never usable.
    pub async fn backup(&self, groups: Vec<GroupId>) -> DbResult<Manifest> {
        let ids: BTreeSet<_> = if groups.is_empty() {
            self.groups.keys().copied().collect()
        } else {
            groups.into_iter().collect()
        };
        for id in &ids {
            self.group(*id)?;
        }
        let mut manifest = Manifest {
            format: FORMAT,
            source: self.node.cluster,
            layout: placement(&self.node.topology).map_err(disk_error)?,
            backup: Uuid::new_v4(),
            groups: Vec::new(),
        };
        let dir = self
            .node
            .home
            .join("backups")
            .join(manifest.backup.to_string());
        disk({
            let dir = dir.clone();
            move || {
                let parent = dir.parent().context("missing backup parent")?;
                if !parent.try_exists()? {
                    config::make_dir(parent)?;
                }
                ensure!(
                    fs::symlink_metadata(parent)?.is_dir(),
                    "invalid backup directory"
                );
                config::make_dir(&dir)?;
                fs::File::open(parent)?.sync_all()?;
                Ok(())
            }
        })
        .await?;
        for id in ids {
            let copy = self
                .group(id)?
                .read(|image| Ok(image.backup_data()))
                .await?;
            let path = dir.clone();
            let layout = manifest.layout.clone();
            let source = manifest.source;
            manifest
                .groups
                .push(disk(move || save(&path, source, &layout, id, copy)).await?);
        }
        disk(move || {
            write_private(
                &dir.join("manifest.json"),
                serde_json::to_vec_pretty(&manifest)?,
            )?;
            fs::File::open(&dir)?.sync_all()?;
            Ok(manifest)
        })
        .await
    }
}

/// Pin the same complete set of images in every bootstrap fingerprint.
/// Multiple manifests are useful when no one peer is allowed every group.
pub fn recovery_plan(top: &Topology, paths: &[PathBuf]) -> Result<BTreeMap<String, String>> {
    let layout = Layout::build(top)?;
    let digest = placement(top)?;
    let mut source = None;
    let mut plan = BTreeMap::new();
    for path in paths {
        ensure!(
            fs::metadata(path)?.len() <= 1024 * 1024,
            "manifest is too large"
        );
        let manifest: Manifest = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(
            manifest.format == FORMAT && manifest.layout == digest,
            "restore would change placement or schema"
        );
        ensure!(
            !manifest.source.is_nil() && *source.get_or_insert(manifest.source) == manifest.source,
            "mixed backup sources"
        );
        for a in manifest.groups {
            ensure!(
                layout.groups.contains_key(&a.group)
                    && a.bytes <= MAX_SNAPSHOT
                    && hex::decode(&a.sha256)?.len() == 32
                    && plan.insert(a.group.to_string(), a.sha256).is_none(),
                "invalid or duplicate group {}",
                a.group
            );
        }
    }
    ensure!(
        paths.is_empty() || plan.len() == layout.groups.len(),
        "restore requires a manifest for every group"
    );
    Ok(plan)
}

fn read_archive(path: &Path, expected: &str) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("missing archive {}", path.display()))?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_SNAPSHOT as u64,
        "invalid backup file"
    );
    let data = fs::read(path)?;
    ensure!(hash(&data) == expected, "archive checksum mismatch");
    Ok(data)
}

/// Stage only locally authorized archives. This never opens or copies any
/// other group's data and never overwrites a running or initialized peer.
pub fn stage(node: &Node, sources: &[PathBuf]) -> Result<Vec<GroupId>> {
    ensure!(
        !node.restore.is_empty()
            && node.home.join("bootstrap").try_exists()?
            && !node.home.join("initialized").try_exists()?,
        "restore requires fresh recovery bootstrap"
    );
    let layout = Layout::build(&node.topology)?;
    let dir = node.home.join("restore");
    if !dir.try_exists()? {
        config::make_dir(&dir)?;
    }
    ensure!(
        fs::symlink_metadata(&dir)?.is_dir(),
        "invalid recovery directory"
    );
    let mut staged = Vec::new();
    for g in layout
        .groups
        .values()
        .filter(|g| g.voters.contains(&node.node))
    {
        let expected = &node.restore[&g.id.to_string()];
        let dest = dir.join(name(g.id));
        if !dest.try_exists()? {
            let path = sources
                .iter()
                .map(|s| s.join(name(g.id)))
                .find(|p| p.is_file())
                .with_context(|| format!("missing local backup for group {}", g.id))?;
            let bytes = read_archive(&path, expected)?;
            let tmp = dir.join(format!("{}.tmp", Uuid::new_v4()));
            write_private(&tmp, bytes)?;
            fs::hard_link(&tmp, &dest)?;
            fs::remove_file(tmp)?;
        }
        load(node, &layout, g.id)?;
        staged.push(g.id);
    }
    fs::File::open(dir)?.sync_all()?;
    fs::File::open(&node.home)?.sync_all()?;
    Ok(staged)
}

pub(super) fn load(node: &Node, layout: &Layout, id: GroupId) -> Result<Machine> {
    let path = node.home.join("restore").join(name(id));
    let bytes = read_archive(&path, &node.restore[&id.to_string()])?;
    let ((version, source, scope, group, mut machine), rest): (
        (u16, Uuid, String, GroupId, Machine),
        _,
    ) = postcard::take_from_bytes(&bytes)?;
    ensure!(
        version == FORMAT
            && source != node.cluster
            && group == id
            && scope == placement(&node.topology)?
            && rest.is_empty(),
        "archive has the wrong placement or format"
    );
    machine.validate_image(layout, id)?;
    // A restored cluster has fresh cursors, receipts and log indexes.
    machine.revision = 1;
    Ok(machine)
}
