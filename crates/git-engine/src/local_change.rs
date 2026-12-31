use git2::{IndexAddOption, Oid, Repository, Signature};
use shared_errors::{Error, Result};
use shared_types::LocalChange;

use crate::branches::default_branch_names;
use crate::repository::{git_err, open_repository};

const OPERATION: &str = "local_change_range";
const EVERY_PATH: [&str; 1] = ["*"];
const SNAPSHOT_NAME: &str = "GitVane";
const SNAPSHOT_EMAIL: &str = "snapshot@gitvane.invalid";
const SNAPSHOT_MESSAGE: &str = "unfinished work snapshot";
const REMOTE_PREFIX: &str = "origin/";

pub fn local_change_range(repo_path: &str, change: LocalChange) -> Result<(String, String)> {
    let repo = open_repository(repo_path)?;
    let failed = |error| git_err(OPERATION, error);
    let head = repo.head().and_then(|head| head.peel_to_commit()).map_err(failed)?;
    let (base, tip) = match change {
        LocalChange::Unfinished => (head.id(), snapshot(&repo, &head)?),
        LocalChange::Branch => {
            let base = default_tip(&repo)?;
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
    let author = Signature::now(SNAPSHOT_NAME, SNAPSHOT_EMAIL).map_err(failed)?;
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
