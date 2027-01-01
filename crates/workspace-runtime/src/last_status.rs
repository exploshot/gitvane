use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::RepositoryStatus;
use store::{LastStatus, SqlStore};

use crate::lore::LoreRepository;
use crate::unix_millis;

const CLOCK_UNAVAILABLE: &str = "the system clock cannot date a status";

pub fn remember(store: &SqlStore, worktree: &Path, status: RepositoryStatus) -> Result<()> {
    let read_at_millis = unix_millis::now()
        .map_err(|_| Error::Validation { reason: CLOCK_UNAVAILABLE.to_owned() })?;
    let status = RepositoryStatus { merge_state: None, ..status };
    store.remember_status(worktree, &LastStatus { read_at_millis, status })
}

pub fn known(store: &SqlStore, worktree: &Path) -> Result<Option<LastStatus>> {
    let Some(last) = store.last_status(worktree)? else {
        return Ok(None);
    };
    let Some(path) = worktree.to_str() else {
        return Ok(None);
    };
    if let Some(lore) = LoreRepository::at(worktree) {
        let head_sha = lore.status(&|| Ok(()))?.head_sha;
        return Ok(Some(last).filter(|last| last.status.head_sha == head_sha));
    }
    let (head_sha, branch) =
        crate::jujutsu::with_own_head(worktree, || engine_git::resolve_head_state(path))?;
    Ok(Some(last).filter(|last| last.status.head_sha == head_sha && last.status.head == branch))
}
