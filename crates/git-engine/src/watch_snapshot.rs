use std::collections::BTreeMap;

use git2::ErrorCode;
use serde::Serialize;
use shared_errors::Result;

use crate::repository::{git_err, open_repository};

const MAX_SNAPSHOT_REFS: usize = 4096;
const MAX_REF_BYTES: usize = 256;
const OPERATION: &str = "repository_watch_snapshot";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepositoryWatchSnapshot {
    pub head_oid: Option<String>,
    pub refs: BTreeMap<String, String>,
    pub truncated: bool,
}

pub struct RepositoryWatchSnapshotReader {
    repo: git2::Repository,
}

impl RepositoryWatchSnapshotReader {
    pub fn open(repo_path: &str) -> Result<Self> {
        Ok(Self { repo: open_repository(repo_path)? })
    }

    pub fn snapshot(&self) -> Result<RepositoryWatchSnapshot> {
        snapshot(&self.repo)
    }

    pub fn snapshot_after_changes(
        &self,
        previous: &RepositoryWatchSnapshot,
        changed_refs: Option<&[String]>,
    ) -> Result<RepositoryWatchSnapshot> {
        let Some(changed_refs) = changed_refs else { return self.snapshot() };
        if previous.truncated || changed_refs.len() > MAX_SNAPSHOT_REFS {
            return self.snapshot();
        }
        let mut current = previous.clone();
        current.head_oid = head_oid(&self.repo)?;
        for name in changed_refs {
            if name.starts_with(crate::discard::DISCARD_REF_PREFIX) {
                continue;
            }
            if name.len() > MAX_REF_BYTES
                || !name.starts_with("refs/")
                || name.chars().any(char::is_control)
                || !git2::Reference::is_valid_name(name)
            {
                return self.snapshot();
            }
            match self.repo.find_reference(name) {
                Ok(reference) => {
                    let target = reference_target(&reference)?;
                    match target {
                        Some(target) => {
                            current.refs.insert(name.clone(), target);
                        }
                        None => return self.snapshot(),
                    }
                }
                Err(error) if error.code() == ErrorCode::NotFound => {
                    current.refs.remove(name);
                }
                Err(error) => return Err(git_err(OPERATION, error)),
            }
        }
        if current.head_oid != previous.head_oid {
            match self.repo.head() {
                Ok(head) => {
                    let name = head.name().map_err(|error| git_err(OPERATION, error))?;
                    if let Some(oid) = head.target()
                        && name.starts_with("refs/")
                    {
                        current.refs.insert(name.to_owned(), oid.to_string());
                    }
                }
                Err(error)
                    if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => {}
                Err(error) => return Err(git_err(OPERATION, error)),
            }
        }
        if current.refs.len() > MAX_SNAPSHOT_REFS {
            return self.snapshot();
        }
        Ok(current)
    }
}

pub fn repository_watch_snapshot(repo_path: &str) -> Result<RepositoryWatchSnapshot> {
    RepositoryWatchSnapshotReader::open(repo_path)?.snapshot()
}

fn snapshot(repo: &git2::Repository) -> Result<RepositoryWatchSnapshot> {
    let head_oid = head_oid(repo)?;
    let mut snapshot =
        RepositoryWatchSnapshot { head_oid, refs: BTreeMap::new(), truncated: false };
    let mut counted = 0usize;
    for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        let name = reference.name().map_err(|error| git_err(OPERATION, error))?;
        if name.starts_with(crate::discard::DISCARD_REF_PREFIX) {
            continue;
        }
        if counted == MAX_SNAPSHOT_REFS {
            snapshot.truncated = true;
            break;
        }
        counted += 1;
        if name.len() > MAX_REF_BYTES
            || !name.starts_with("refs/")
            || name.chars().any(char::is_control)
        {
            snapshot.truncated = true;
            continue;
        }
        let Some(target) = reference_target(&reference)? else {
            snapshot.truncated = true;
            continue;
        };
        snapshot.refs.insert(name.to_owned(), target);
    }
    Ok(snapshot)
}

pub(crate) fn head_oid(repo: &git2::Repository) -> Result<Option<String>> {
    Ok(match repo.head() {
        Ok(head) => head.target().map(|oid| oid.to_string()),
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    })
}

fn reference_target(reference: &git2::Reference<'_>) -> Result<Option<String>> {
    match (
        reference.target(),
        reference.symbolic_target().map_err(|error| git_err(OPERATION, error))?,
    ) {
        (Some(oid), _) => Ok(Some(oid.to_string())),
        (_, Some(target)) if target.len() <= MAX_REF_BYTES => Ok(Some(target.to_owned())),
        _ => Ok(None),
    }
}
