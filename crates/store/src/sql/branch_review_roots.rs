// see NGG-3884
use std::collections::BTreeSet;

use shared_errors::Result;

use crate::engine::{BRANCH_REVIEW_ROOTS, RecordKey, WriteSet};
use crate::sql::worker::SqlStore;

pub fn reviewed_branches(store: &SqlStore) -> Result<Vec<String>> {
    let mut branches = Vec::new();
    for (key, _) in store.durable().scan(&BRANCH_REVIEW_ROOTS)? {
        branches.extend(key.texts()?.pop());
    }
    Ok(branches)
}

pub fn review_roots(store: &SqlStore) -> Result<BTreeSet<String>> {
    let roots = store.durable().scan(&BRANCH_REVIEW_ROOTS)?;
    Ok(roots.into_iter().map(|(_, record)| record.value).collect())
}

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
