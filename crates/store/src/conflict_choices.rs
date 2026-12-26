use shared_errors::Result;

use crate::SqlStore;
use crate::engine::{CONFLICT_CHOICES, RecordKey};

fn record_key(worktree_path: &str, scope: &str) -> RecordKey {
    RecordKey::new().text(worktree_path).text(scope)
}

pub fn get_conflict_choices(
    store: &SqlStore,
    worktree_path: &str,
    scope: &str,
) -> Result<Option<String>> {
    let key = record_key(worktree_path, scope);
    Ok(store.durable().get(&CONFLICT_CHOICES, &key)?.map(|record| record.value))
}

pub fn put_conflict_choices(
    store: &SqlStore,
    worktree_path: &str,
    scope: &str,
    kept: String,
) -> Result<()> {
    let key = record_key(worktree_path, scope);
    store.durable().put(&CONFLICT_CHOICES, &key, &kept)?;
    Ok(())
}

pub fn delete_conflict_choices(store: &SqlStore, worktree_path: &str, scope: &str) -> Result<()> {
    let key = record_key(worktree_path, scope);
    store.durable().delete_if_present(&CONFLICT_CHOICES, &key)?;
    Ok(())
}
