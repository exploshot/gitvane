use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{
    Delta, Diff, DiffFindOptions, DiffOptions, ErrorCode, ObjectType, Oid, Patch, Tree,
    TreeWalkMode, TreeWalkResult,
};
use regex::bytes::{Regex, RegexBuilder};
use shared_errors::Error;
use shared_types::{
    HistorySearchHit, HistorySearchMode, HistorySearchOutcome, HistorySearchRequest,
};

use crate::repository::{git_err, open_repository};
use crate::validation::validated_diff_path;

const OPERATION: &str = "history_search";
const MAX_PATTERN_BYTES: usize = 4096;
pub const MAX_HISTORY_SEARCH_COMMITS: u32 = 10_000;
pub const MAX_HISTORY_SEARCH_HITS: usize = 500;
const MAX_DELTAS: usize = 1024;
const MAX_BLOB_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_HISTORY_SEARCH_SUMMARY_CHARS: usize = 200;
const REGEX_SIZE_LIMIT: usize = 2 * 1024 * 1024;
const REGEX_DFA_SIZE_LIMIT: usize = 2 * 1024 * 1024;
const INVALID_PATTERN: &str = "history search pattern must be nonempty and at most 4096 bytes";
const OVERSIZED_DIFF: &str = "history search diff exceeds its file bound";

pub fn search_history(
    repo_path: &str,
    request: &HistorySearchRequest,
    progress: impl Fn(u32) -> Result<(), Error>,
) -> Result<HistorySearchOutcome, Error> {
    if request.pattern.is_empty() || request.pattern.len() > MAX_PATTERN_BYTES {
        return Err(Error::Validation { reason: INVALID_PATTERN.to_owned() });
    }
    let path = request.path.as_deref().map(validated_diff_path).transpose()?;
    let pattern = match request.mode {
        HistorySearchMode::Occurrences => None,
        HistorySearchMode::ChangedLines => Some(
            RegexBuilder::new(&request.pattern)
                .size_limit(REGEX_SIZE_LIMIT)
                .dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
                .build()
                .map_err(|error| Error::Validation { reason: error.to_string() })?,
        ),
    };
    let repo = open_repository(repo_path)?;
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
        .map_err(|error| git_err(OPERATION, error))?;
    match walk.push_head() {
        Ok(()) => (),
        Err(error) if error.code() == ErrorCode::UnbornBranch => {
            return Ok(HistorySearchOutcome { hits: Vec::new(), examined: 0, truncated: false });
        }
        Err(error) => return Err(git_err(OPERATION, error)),
    }
    let mut hits = Vec::new();
    let mut examined = 0;
    let mut truncated = false;
    for next in walk {
        if examined == MAX_HISTORY_SEARCH_COMMITS || hits.len() == MAX_HISTORY_SEARCH_HITS {
            truncated = true;
            break;
        }
        progress(examined)?;
        let oid = next.map_err(|error| git_err(OPERATION, error))?;
        let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        examined += 1;
        if commit.parent_count() > 1 {
            continue;
        }
        let tree = commit.tree().map_err(|error| git_err(OPERATION, error))?;
        let parent_tree = if commit.parent_count() == 0 {
            None
        } else {
            Some(
                commit
                    .parent(0)
                    .map_err(|error| git_err(OPERATION, error))?
                    .tree()
                    .map_err(|error| git_err(OPERATION, error))?,
            )
        };
        let mut options = DiffOptions::new();
        if let Some(path) = path.as_ref() {
            options.pathspec(path.as_path());
            options.disable_pathspec_match(true);
        }
        let mut diff = repo
            .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), Some(&mut options))
            .map_err(|error| git_err(OPERATION, error))?;
        if diff.deltas().count() > MAX_DELTAS {
            return Err(Error::Validation { reason: OVERSIZED_DIFF.to_owned() });
        }
        progress(examined)?;
        let mut find_options = DiffFindOptions::new();
        find_options.renames(true);
        diff.find_similar(Some(&mut find_options)).map_err(|error| git_err(OPERATION, error))?;
        if commit_matches(
            &repo,
            &diff,
            parent_tree.as_ref(),
            &tree,
            request,
            path.as_deref(),
            pattern.as_ref(),
            &|| progress(examined),
        )? {
            hits.push(HistorySearchHit {
                sha: oid.to_string(),
                summary: String::from_utf8_lossy(
                    commit.message_bytes().split(|byte| *byte == b'\n').next().ok_or_else(
                        || Error::Repo {
                            operation: OPERATION,
                            path: None,
                            detail: "commit message has no first line".to_owned(),
                        },
                    )?,
                )
                .chars()
                .take(MAX_HISTORY_SEARCH_SUMMARY_CHARS)
                .collect(),
            });
        }
    }
    progress(examined)?;
    Ok(HistorySearchOutcome { hits, examined, truncated })
}

fn commit_matches(
    repo: &git2::Repository,
    diff: &Diff<'_>,
    parent_tree: Option<&Tree<'_>>,
    tree: &Tree<'_>,
    request: &HistorySearchRequest,
    path: Option<&Path>,
    pattern: Option<&Regex>,
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<bool, Error> {
    for (index, delta) in diff.deltas().enumerate() {
        checkpoint()?;
        if delta.old_file().mode() == git2::FileMode::Commit
            || delta.new_file().mode() == git2::FileMode::Commit
        {
            continue;
        }
        if path.is_some_and(|path| {
            delta.old_file().path() != Some(path) && delta.new_file().path() != Some(path)
        }) {
            continue;
        }
        if path.is_some() && pure_rename(parent_tree, tree, &delta, checkpoint)? {
            continue;
        }
        match request.mode {
            HistorySearchMode::Occurrences => {
                let old = blob_bytes(repo, delta.old_file().id())?;
                let new = blob_bytes(repo, delta.new_file().id())?;
                if count_occurrences(&old, request.pattern.as_bytes())
                    != count_occurrences(&new, request.pattern.as_bytes())
                {
                    return Ok(true);
                }
            }
            HistorySearchMode::ChangedLines => {
                let _ = blob_bytes(repo, delta.old_file().id())?;
                let _ = blob_bytes(repo, delta.new_file().id())?;
                let Some(mut patch) =
                    Patch::from_diff(diff, index).map_err(|error| git_err(OPERATION, error))?
                else {
                    continue;
                };
                let regex = pattern.ok_or_else(|| Error::Repo {
                    operation: OPERATION,
                    path: None,
                    detail: "compiled search pattern is missing".to_owned(),
                })?;
                for hunk in 0..patch.num_hunks() {
                    checkpoint()?;
                    let (_, line_count) =
                        patch.hunk(hunk).map_err(|error| git_err(OPERATION, error))?;
                    for line_index in 0..line_count {
                        let line = patch
                            .line_in_hunk(hunk, line_index)
                            .map_err(|error| git_err(OPERATION, error))?;
                        if matches!(line.origin(), '+' | '-') && regex.is_match(line.content()) {
                            return Ok(true);
                        }
                    }
                }
            }
        }
    }
    Ok(false)
}

fn pure_rename(
    parent_tree: Option<&Tree<'_>>,
    tree: &Tree<'_>,
    delta: &git2::DiffDelta<'_>,
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<bool, Error> {
    let Some(parent_tree) = parent_tree else {
        return Ok(false);
    };
    let (oid, source_tree, opposite_tree) = match delta.status() {
        Delta::Added => (delta.new_file().id(), parent_tree, tree),
        Delta::Deleted => (delta.old_file().id(), tree, parent_tree),
        _ => return Ok(false),
    };
    if oid.is_zero() {
        return Ok(false);
    }
    moved_blob_exists(source_tree, opposite_tree, oid, checkpoint)
}

fn moved_blob_exists(
    source_tree: &Tree<'_>,
    opposite_tree: &Tree<'_>,
    oid: Oid,
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<bool, Error> {
    let mut moved = false;
    let mut failure = None;
    let walked = source_tree.walk(TreeWalkMode::PreOrder, |root, entry| {
        if let Err(error) = checkpoint() {
            failure = Some(error);
            return TreeWalkResult::Abort;
        }
        if entry.kind() != Some(ObjectType::Blob) || entry.id() != oid {
            return TreeWalkResult::Ok;
        }
        let mut path = root.as_bytes().to_vec();
        path.extend_from_slice(entry.name_bytes());
        match opposite_tree.get_path(Path::new(OsStr::from_bytes(&path))) {
            Ok(_) => TreeWalkResult::Ok,
            Err(error) if error.code() == ErrorCode::NotFound => {
                moved = true;
                TreeWalkResult::Abort
            }
            Err(error) => {
                failure = Some(git_err(OPERATION, error));
                TreeWalkResult::Abort
            }
        }
    });
    if let Some(error) = failure {
        return Err(error);
    }
    if moved {
        return Ok(true);
    }
    walked.map_err(|error| git_err(OPERATION, error))?;
    Ok(false)
}

fn blob_bytes(repo: &git2::Repository, oid: Oid) -> Result<Vec<u8>, Error> {
    if oid.is_zero() {
        return Ok(Vec::new());
    }
    let blob = repo.find_blob(oid).map_err(|error| git_err(OPERATION, error))?;
    if blob.size() > MAX_BLOB_BYTES {
        return Err(Error::Validation { reason: OVERSIZED_DIFF.to_owned() });
    }
    Ok(blob.content().to_vec())
}

fn count_occurrences(content: &[u8], pattern: &[u8]) -> usize {
    let mut count = 0;
    let mut remaining = content;
    while let Some(position) = remaining.windows(pattern.len()).position(|window| window == pattern)
    {
        count += 1;
        remaining = &remaining[position + pattern.len()..];
    }
    count
}
