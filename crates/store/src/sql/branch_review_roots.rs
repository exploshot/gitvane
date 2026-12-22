// see NGG-3884
use shared_errors::Result;

use crate::engine::{BRANCH_REVIEW_ROOTS, RecordKey, WriteSet};
use crate::sql::worker::SqlStore;

pub fn branch_review_root(
    store: &SqlStore,
    repository: &str,
    branch: &str,
    derive: impl FnOnce() -> Result<String>,
) -> Result<String> {
    let key = RecordKey::new().text(repository).text(branch);
    if let Some(record) = store.durable().get(&BRANCH_REVIEW_ROOTS, &key)? {
        return Ok(record.value);
    }
    let derived = derive()?;
    store.durable().commit_optimistic(|snapshot| {
        if let Some(record) = snapshot.get(&BRANCH_REVIEW_ROOTS, &key)? {
            return Ok((WriteSet::new(), record.value));
        }
        let mut writes = WriteSet::new();
        writes.put(&BRANCH_REVIEW_ROOTS, &key, &derived)?;
        Ok((writes, derived.clone()))
    })
}

pub fn branch_review_roots(store: &SqlStore, repository: &str) -> Result<Vec<(String, String)>> {
    let prefix = RecordKey::new().text(repository);
    let mut roots = Vec::new();
    for (key, record) in store.durable().snapshot()?.scan_prefix(&BRANCH_REVIEW_ROOTS, &prefix)? {
        if let Some(branch) = key.texts()?.into_iter().nth(1) {
            roots.push((branch, record.value));
        }
    }
    Ok(roots)
}
