use git2::{Delta, DiffOptions, ErrorCode, Oid, Patch};
use shared_errors::Error;

use crate::repository::{git_err, open_repository};

const MAP_LINE: &str = "map_line_between_commits";
const LINE_OVERFLOW: &str = "mapped line is outside the supported range";
const NO_CONTEXT_LINES: u32 = 0;
const FIRST_DELTA: usize = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineMapping {
    Mapped { line: u64 },
    Outdated,
}

pub fn map_line_between_commits(
    repo_path: &str,
    old_commit: &str,
    new_commit: &str,
    path: &str,
    line: u64,
) -> Result<LineMapping, Error> {
    let repo = open_repository(repo_path)?;
    let Some(old_tree) = commit_tree(&repo, old_commit)? else {
        return Ok(LineMapping::Outdated);
    };
    let Some(new_tree) = commit_tree(&repo, new_commit)? else {
        return Ok(LineMapping::Outdated);
    };
    let mut options = DiffOptions::new();
    options.pathspec(path).disable_pathspec_match(true).context_lines(NO_CONTEXT_LINES);
    let diff = repo
        .diff_tree_to_tree(Some(&old_tree), Some(&new_tree), Some(&mut options))
        .map_err(|error| git_err(MAP_LINE, error))?;
    let Some(delta) = diff.get_delta(FIRST_DELTA) else {
        return Ok(LineMapping::Mapped { line });
    };
    if delta.status() != Delta::Modified {
        return Ok(LineMapping::Outdated);
    }
    let Some(patch) =
        Patch::from_diff(&diff, FIRST_DELTA).map_err(|error| git_err(MAP_LINE, error))?
    else {
        return Ok(LineMapping::Outdated);
    };
    let mut offset: i64 = 0;
    for index in 0..patch.num_hunks() {
        let (hunk, _) = patch.hunk(index).map_err(|error| git_err(MAP_LINE, error))?;
        let old_start = u64::from(hunk.old_start());
        let old_lines = u64::from(hunk.old_lines());
        let before = if old_lines == 0 { line <= old_start } else { line < old_start };
        if before {
            break;
        }
        if old_lines > 0 && line < old_start + old_lines {
            return Ok(LineMapping::Outdated);
        }
        offset += i64::from(hunk.new_lines()) - i64::from(hunk.old_lines());
    }
    let shifted = i64::try_from(line)
        .ok()
        .and_then(|value| value.checked_add(offset))
        .and_then(|value| u64::try_from(value).ok())
        .ok_or_else(|| Error::Validation { reason: LINE_OVERFLOW.to_owned() })?;
    Ok(LineMapping::Mapped { line: shifted })
}

fn commit_tree<'repo>(
    repo: &'repo git2::Repository,
    commit: &str,
) -> Result<Option<git2::Tree<'repo>>, Error> {
    let oid = Oid::from_str(commit)
        .map_err(|_| Error::RevisionInvalid { revision: commit.to_owned() })?;
    match repo.find_commit(oid) {
        Ok(found) => found.tree().map(Some).map_err(|error| git_err(MAP_LINE, error)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(MAP_LINE, error)),
    }
}
