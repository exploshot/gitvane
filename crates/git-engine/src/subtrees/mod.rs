mod fetch_process;
mod mutation;
mod trailers;

pub use mutation::{
    SubtreeSource, add_subtree, add_subtree_with_remote, pull_subtree, pull_subtree_with_remote,
    push_subtree_with_remote, subtree_push_credential_identity, subtree_source,
};

use git2::{ErrorCode, Sort};
use shared_errors::Error;
use shared_types::{SubtreeEntry, SubtreeListing};
use std::collections::BTreeMap;

use crate::repository::{git_err, open_repository};
use crate::scan_checkpoint::{SCAN_TIME_BUDGET, is_budget_exhausted, with_deadline};
use crate::subtrees::trailers::parse_subtree_trailers;

const SUBTREE_DISCOVERY_OPERATION: &str = "list_subtrees";
// see NGG-193: bounds history walk cost on large repositories.
const MAX_SUBTREE_WALK_COMMITS: usize = 5_000;
const SCAN_OPERATION: &str = "subtree scan";

pub fn list_subtrees<F>(repo_path: &str, checkpoint: F) -> Result<SubtreeListing, Error>
where
    F: Fn() -> Result<(), Error>,
{
    match scan_subtrees(repo_path, &checkpoint) {
        Err(error) if is_budget_exhausted(&error, SCAN_OPERATION) => {
            Ok(SubtreeListing { entries: Vec::new(), complete: false, malformed_count: 0 })
        }
        outcome => outcome,
    }
}

fn scan_subtrees(
    repo_path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<SubtreeListing, Error> {
    let bounded = with_deadline(checkpoint, SCAN_TIME_BUDGET, SCAN_OPERATION);
    let checkpoint: &dyn Fn() -> Result<(), Error> = &bounded;
    checkpoint()?;

    let repository = open_repository(repo_path)?;
    let head_oid = match repository.head() {
        Ok(reference) => reference.target(),
        Err(error) if error.code() == ErrorCode::UnbornBranch => None,
        Err(error) => return Err(git_err(SUBTREE_DISCOVERY_OPERATION, error)),
    };
    let Some(head_oid) = head_oid else {
        return Ok(SubtreeListing { entries: Vec::new(), complete: true, malformed_count: 0 });
    };

    let mut walk = repository.revwalk().map_err(|err| git_err(SUBTREE_DISCOVERY_OPERATION, err))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
        .map_err(|err| git_err(SUBTREE_DISCOVERY_OPERATION, err))?;
    walk.push(head_oid).map_err(|err| git_err(SUBTREE_DISCOVERY_OPERATION, err))?;

    let mut entries: BTreeMap<String, SubtreeEntry> = BTreeMap::new();
    let mut skipped_malformed_trailers: usize = 0;
    for step in walk.by_ref().take(MAX_SUBTREE_WALK_COMMITS) {
        checkpoint()?;
        let oid = step.map_err(|err| git_err(SUBTREE_DISCOVERY_OPERATION, err))?;
        let commit =
            repository.find_commit(oid).map_err(|err| git_err(SUBTREE_DISCOVERY_OPERATION, err))?;
        let commit_oid = oid.to_string();
        // see NGG-193: one malformed trailer must not abort the 5,000-commit walk.
        match parse_subtree_trailers(&commit_oid, commit.message_bytes()) {
            Ok(Some(parsed)) => {
                // see NGG-193: only surface a remote hint when the split
                // commit it names still resolves in this repository.
                let split_resolves =
                    match parsed.split_commit.as_deref().and_then(|oid| {
                        crate::validation::parse_repository_oid(&repository, oid).ok()
                    }) {
                        Some(oid) => match repository.find_commit(oid) {
                            Ok(_) => true,
                            Err(error) if error.code() == ErrorCode::NotFound => false,
                            Err(error) => return Err(git_err(SUBTREE_DISCOVERY_OPERATION, error)),
                        },
                        None => false,
                    };
                let remote_hint = if split_resolves { parsed.remote_hint } else { None };
                entries.entry(parsed.prefix.clone()).or_insert(SubtreeEntry {
                    prefix: parsed.prefix,
                    split_commit: parsed.split_commit,
                    mainline_commit: parsed.mainline_commit,
                    remote_hint,
                    last_sync_commit: commit_oid,
                });
            }
            Ok(None) => {}
            Err(error) => {
                skipped_malformed_trailers += 1;
                eprintln!("subtree discovery: skipping malformed trailer at {commit_oid}: {error}");
            }
        }
    }
    if skipped_malformed_trailers > 0 {
        eprintln!(
            "subtree discovery: skipped {skipped_malformed_trailers} \
             commit(s) with malformed git-subtree-* trailers"
        );
    }

    checkpoint()?;
    let complete = match walk.next() {
        None => true,
        Some(Ok(_)) => false,
        Some(Err(error)) => return Err(git_err(SUBTREE_DISCOVERY_OPERATION, error)),
    };
    Ok(SubtreeListing {
        entries: entries.into_values().collect(),
        complete: complete && skipped_malformed_trailers == 0,
        malformed_count: skipped_malformed_trailers,
    })
}
