use git2::{IndexAddOption, Oid, Repository, Signature, Time};
use shared_errors::{Error, Result};
use shared_types::{FitTarget, LocalChange};

use crate::anchor_source::RevisionBlobSource;
use crate::branches::default_branch_names;
use crate::repository::{git_err, open_repository};

const OPERATION: &str = "local_change_range";
const HEAD: &str = "HEAD";
const EVERY_PATH: [&str; 1] = ["*"];
const SNAPSHOT_NAME: &str = "GitVane";
const SNAPSHOT_EMAIL: &str = "snapshot@gitvane.invalid";
const SNAPSHOT_MESSAGE: &str = "unfinished work snapshot";
const REMOTE_PREFIX: &str = "origin/";
const MEMORY_BACKEND_PRIORITY: i32 = 1_000;
const SNAPSHOT_EPOCH_SECONDS: i64 = 0;

pub struct ChangeSource {
    pub source: RevisionBlobSource,
    pub base_oid: String,
    pub head_oid: String,
}

pub fn open_change_source(repo_path: &str, target: &FitTarget) -> Result<ChangeSource> {
    let repo = open_repository(repo_path)?;
    let (base_oid, head_oid) = match target {
        FitTarget::Commits { base, head } => (base.clone(), head.clone()),
        FitTarget::Local(change) => local_range(&repo, *change)?,
    };
    Ok(ChangeSource { source: RevisionBlobSource::of(repo), base_oid, head_oid })
}

fn local_range(repo: &Repository, change: LocalChange) -> Result<(String, String)> {
    let failed = |error| git_err(OPERATION, error);
    let head = crate::staging::head_commit(repo)?
        .ok_or_else(|| Error::RevisionNotFound { revision: HEAD.to_owned() })?;
    let (base, tip) = match change {
        LocalChange::Unfinished => {
            let objects = repo.odb().map_err(failed)?;
            objects.add_new_mempack_backend(MEMORY_BACKEND_PRIORITY).map_err(failed)?;
            (head.id(), snapshot(repo, &head)?)
        }
        LocalChange::Branch => {
            let base = default_tip(repo)?;
            (repo.merge_base(base, head.id()).map_err(failed)?, head.id())
        }
    };
    Ok((base.to_string(), tip.to_string()))
}

fn snapshot(repo: &Repository, head: &git2::Commit<'_>) -> Result<Oid> {
    let failed = |error| git_err(OPERATION, error);
    let mut index = repo.index().map_err(failed)?;
    index.add_all(EVERY_PATH, IndexAddOption::DEFAULT, None).map_err(failed)?;
    index.update_all(EVERY_PATH, None).map_err(failed)?;
    let tree = repo.find_tree(index.write_tree().map_err(failed)?).map_err(failed)?;
    let epoch = Time::new(SNAPSHOT_EPOCH_SECONDS, 0);
    let author = Signature::new(SNAPSHOT_NAME, SNAPSHOT_EMAIL, &epoch).map_err(failed)?;
    repo.commit(None, &author, &author, SNAPSHOT_MESSAGE, &tree, &[head]).map_err(failed)
}

fn default_tip(repo: &Repository) -> Result<Oid> {
    let names = default_branch_names(repo)?;
    let found = names.iter().map(|name| name.trim_start_matches('/')).find_map(|name| {
        [format!("{REMOTE_PREFIX}{name}"), name.to_owned()]
            .iter()
            .find_map(|candidate| repo.revparse_single(candidate).ok())
    });
    match found {
        Some(object) => {
            object.peel_to_commit().map(|commit| commit.id()).map_err(|e| git_err(OPERATION, e))
        }
        None => Err(Error::RevisionNotFound { revision: names.join(", ") }),
    }
}
