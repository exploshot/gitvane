use git2::{Commit, Diff, Patch, Repository};
use sha2::{Digest, Sha256};
use shared_errors::Error;

use crate::repository::git_err;

const OPERATION: &str = "change_identity";
const MISSING_DELTA: &str = "diff entry is missing";
const LINE_ORIGINS: [char; 3] = ['+', '-', ' '];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ChangeId([u8; 32]);

pub(crate) fn change_id(diff: &Diff<'_>) -> Result<Option<ChangeId>, Error> {
    let count = diff.deltas().len();
    if count == 0 {
        return Ok(None);
    }
    let failed = |error| git_err(OPERATION, error);
    let mut hash = Sha256::new();
    for index in 0..count {
        let patch = Patch::from_diff(diff, index).map_err(failed)?;
        let delta = diff
            .get_delta(index)
            .ok_or_else(|| Error::Validation { reason: MISSING_DELTA.to_owned() })?;
        for path in [delta.old_file().path_bytes(), delta.new_file().path_bytes()] {
            if let Some(path) = path {
                hash.update(path);
            }
            hash.update([0]);
        }
        let modes = [delta.old_file().mode(), delta.new_file().mode()];
        if modes[0] != modes[1] {
            for mode in modes {
                hash.update(u32::from(mode).to_be_bytes());
            }
        }
        hash.update([0]);
        match patch {
            Some(patch) if !patch.delta().flags().is_binary() => {
                for hunk in 0..patch.num_hunks() {
                    for line in 0..patch.num_lines_in_hunk(hunk).map_err(failed)? {
                        let line = patch.line_in_hunk(hunk, line).map_err(failed)?;
                        if LINE_ORIGINS.contains(&line.origin()) {
                            hash.update([line.origin() as u8]);
                            hash.update(without_whitespace(line.content()));
                        }
                    }
                }
            }
            _ => {
                hash.update(delta.old_file().id().as_bytes());
                hash.update(delta.new_file().id().as_bytes());
            }
        }
        hash.update([0]);
    }
    Ok(Some(ChangeId(hash.finalize().into())))
}

pub(super) fn commit_change_id(
    repo: &Repository,
    commit: &Commit<'_>,
) -> Result<Option<ChangeId>, Error> {
    let failed = |error| git_err(OPERATION, error);
    let tree = commit.tree().map_err(failed)?;
    let parent = match commit.parent_count() {
        0 => None,
        _ => Some(commit.parent(0).and_then(|parent| parent.tree()).map_err(failed)?),
    };
    change_id(&repo.diff_tree_to_tree(parent.as_ref(), Some(&tree), None).map_err(failed)?)
}

fn without_whitespace(content: &[u8]) -> Vec<u8> {
    content.iter().copied().filter(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r')).collect()
}
