//! Online, read-indexed reconciliation for operators. Compare only matching
//! group revisions. Snapshots keep row references while hashing off the voter.
use super::Database;
use crate::{
    config::GroupId,
    error::{Fault, Result},
    schema::{Row, Table},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::Arc};

#[derive(Serialize)]
pub struct Checksum {
    pub group: GroupId,
    pub revision: u64,
    pub rows: usize,
    pub sha256: String,
}

fn hash(table: &Table, mut rows: Vec<Arc<Row>>) -> Result<String> {
    let indices = table
        .primary_key
        .iter()
        .map(|name| table.index(name))
        .collect::<Result<Vec<_>>>()?;
    // Match the key encoding without copying each key into the sort buffer.
    rows.sort_unstable_by(|a, b| {
        let part = |v: &Option<String>| v.as_ref().map(|s| s.len());
        indices
            .iter()
            .map(|&i| part(&a[i]).cmp(&part(&b[i])).then_with(|| a[i].cmp(&b[i])))
            .find(|ordering| !ordering.is_eq())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut digest = Sha256::new();
    digest.update(b"atoll-rows-v1\0");
    digest.update((table.columns.len() as u32).to_be_bytes());
    digest.update((rows.len() as u64).to_be_bytes());
    for row in rows {
        for cell in row.iter() {
            match cell {
                None => digest.update(u32::MAX.to_be_bytes()),
                Some(s) => {
                    digest.update((s.len() as u32).to_be_bytes());
                    digest.update(s.as_bytes());
                }
            }
        }
    }
    Ok(hex::encode(digest.finalize()))
}

impl Database {
    pub async fn checksums(&self, name: &str, groups: &[GroupId]) -> Result<Vec<Checksum>> {
        let table = self.schema(name).await?;
        let local = self.hosted(name).into_iter().collect::<BTreeSet<_>>();
        let requested = if groups.is_empty() {
            local
        } else {
            let unique = groups.iter().copied().collect::<BTreeSet<_>>();
            if unique.len() != groups.len() {
                return Err(Fault::invalid("duplicate group"));
            }
            if !unique.is_subset(&local) {
                return Err(Fault::forbidden());
            }
            unique
        };
        // Hash one group at a time to bound the number of pinned row versions.
        let mut result = Vec::with_capacity(requested.len());
        for group in requested {
            let layout = self.layout.clone();
            let schema = table.clone();
            let (revision, rows): (u64, Vec<Arc<Row>>) = self
                .group(group)?
                .read(move |m| {
                    if m.schema(&layout, &schema.name)? != schema {
                        return Err(Fault::conflict());
                    }
                    Ok((
                        m.revision,
                        m.tables
                            .get(&schema.name)
                            .map(|t| t.values().cloned().collect())
                            .unwrap_or_default(),
                    ))
                })
                .await?;
            let count = rows.len();
            let schema = table.clone();
            let sha256 = tokio::task::spawn_blocking(move || hash(&schema, rows))
                .await
                .map_err(|_| Fault::internal())??;
            result.push(Checksum {
                group,
                revision,
                rows: count,
                sha256,
            });
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Topology;

    #[test]
    fn deterministic_with_null_empty_text_and_composite_keys() {
        let top = Topology::local(3, 7432).unwrap();
        let table = top.tables.iter().find(|t| t.name == "orders").unwrap();
        let row = |name: &str, id: i64, market: Option<&str>| {
            Arc::new(
                table
                    .json_row(
                        &serde_json::json!({"customer_id":name,"id":id,"market":market}),
                        false,
                    )
                    .unwrap(),
            )
        };
        let a = row("z", 2, None);
        let b = row("ee", 1, Some("🌊"));
        let c = row("z", 11, Some(""));
        let expected = hash(table, vec![a.clone(), b.clone(), c.clone()]).unwrap();
        assert_eq!(
            hash(table, vec![b.clone(), c.clone(), a]).unwrap(),
            expected
        );
        assert_ne!(
            hash(table, vec![b, c, row("z", 2, Some(""))]).unwrap(),
            expected
        );
    }
}
