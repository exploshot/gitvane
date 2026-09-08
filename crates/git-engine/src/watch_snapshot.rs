use std::collections::BTreeMap;

use git2::ErrorCode;
use serde::Serialize;
use shared_errors::Result;

use crate::repository::{git_err, open_repository};

const MAX_SNAPSHOT_REFS: usize = 4096;
const MAX_REF_BYTES: usize = 256;
const OPERATION: &str = "repository_watch_snapshot";

#[derive(Clone, Debug, Serialize)]
pub struct RepositoryWatchSnapshot {
    pub head_oid: Option<String>,
    pub refs: BTreeMap<String, String>,
    pub truncated: bool,
}

pub fn repository_watch_snapshot(repo_path: &str) -> Result<RepositoryWatchSnapshot> {
    let repo = open_repository(repo_path)?;
    let head_oid = match repo.head() {
        Ok(head) => head.target().map(|oid| oid.to_string()),
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let mut snapshot =
        RepositoryWatchSnapshot { head_oid, refs: BTreeMap::new(), truncated: false };
    for (index, reference) in
        repo.references().map_err(|error| git_err(OPERATION, error))?.enumerate()
    {
        if index == MAX_SNAPSHOT_REFS {
            snapshot.truncated = true;
            break;
        }
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        let name = reference.name().map_err(|error| git_err(OPERATION, error))?;
        if name.len() > MAX_REF_BYTES
            || !name.starts_with("refs/")
            || name.chars().any(char::is_control)
        {
            snapshot.truncated = true;
            continue;
        }
        let target = match (
            reference.target(),
            reference.symbolic_target().map_err(|error| git_err(OPERATION, error))?,
        ) {
            (Some(oid), _) => oid.to_string(),
            (_, Some(target)) if target.len() <= MAX_REF_BYTES => target.to_owned(),
            _ => {
                snapshot.truncated = true;
                continue;
            }
        };
        snapshot.refs.insert(name.to_owned(), target);
    }
    Ok(snapshot)
}
