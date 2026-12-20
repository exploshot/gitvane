use git2::{Diff, DiffFindOptions, DiffOptions, ErrorCode, ObjectType, Oid, Patch};
use regex::bytes::{Regex, RegexBuilder};
use shared_errors::Error;
use shared_types::{
    HistorySearchHit, HistorySearchMode, HistorySearchOutcome, HistorySearchRequest,
};

use crate::repository::{FirstParentTreeError, first_parent_tree, git_err, open_repository};
use crate::validation::validated_diff_path;

const OPERATION: &str = "history_search";
const MAX_PATTERN_BYTES: usize = 4096;
pub const MAX_HISTORY_SEARCH_COMMITS: u32 = 10_000;
pub const MAX_HISTORY_SEARCH_HITS: usize = 500;
pub const MIN_OID_PREFIX_CHARS: usize = 4;
const MAX_DELTAS: usize = 1024;
const MAX_BLOB_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_HISTORY_SEARCH_SUMMARY_CHARS: usize = 200;
const REGEX_SIZE_LIMIT: usize = 2 * 1024 * 1024;
const REGEX_DFA_SIZE_LIMIT: usize = 2 * 1024 * 1024;
const INVALID_PATTERN: &str = "history search pattern must be nonempty and at most 4096 bytes";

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
    if path.is_none()
        && let Some(commit) = commit_by_oid_prefix(&repo, &request.pattern)?
    {
        return Ok(HistorySearchOutcome {
            hits: vec![search_hit(&commit)?],
            examined: 1,
            truncated: false,
        });
    }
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
        let parent_tree = first_parent_tree(&commit).map_err(|error| match error {
            FirstParentTreeError::Parent(error) | FirstParentTreeError::Tree(error) => {
                git_err(OPERATION, error)
            }
        })?;
        let mut options = DiffOptions::new();
        if let Some(path) = path.as_ref() {
            options.pathspec(path.as_path()).map_err(|error| git_err(OPERATION, error))?;
            options.disable_pathspec_match(true);
        }
        let mut diff = repo
            .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), Some(&mut options))
            .map_err(|error| git_err(OPERATION, error))?;
        if diff.deltas().count() > MAX_DELTAS {
            truncated = true;
            continue;
        }
        progress(examined)?;
        let checkpoint = || progress(examined);
        let verdict = match commit_matches(&repo, &diff, request, pattern.as_ref(), &checkpoint)? {
            Verdict::Miss => Verdict::Miss,
            Verdict::Match | Verdict::Oversized => {
                let mut find_options = DiffFindOptions::new();
                find_options.renames(true);
                diff.find_similar(Some(&mut find_options))
                    .map_err(|error| git_err(OPERATION, error))?;
                commit_matches(&repo, &diff, request, pattern.as_ref(), &checkpoint)?
            }
        };
        match verdict {
            Verdict::Match => hits.push(search_hit(&commit)?),
            Verdict::Miss => (),
            Verdict::Oversized => truncated = true,
        }
    }
    progress(examined)?;
    Ok(HistorySearchOutcome { hits, examined, truncated })
}

fn search_hit(commit: &git2::Commit<'_>) -> Result<HistorySearchHit, Error> {
    let first_line =
        commit.message_bytes().split(|byte| *byte == b'\n').next().ok_or_else(|| Error::Repo {
            operation: OPERATION,
            path: None,
            detail: "commit message has no first line".to_owned(),
        })?;
    Ok(HistorySearchHit {
        sha: commit.id().to_string(),
        summary: String::from_utf8_lossy(first_line)
            .chars()
            .take(MAX_HISTORY_SEARCH_SUMMARY_CHARS)
            .collect(),
    })
}

fn commit_by_oid_prefix<'repo>(
    repo: &'repo git2::Repository,
    pattern: &str,
) -> Result<Option<git2::Commit<'repo>>, Error> {
    let max_oid_chars = crate::validation::repository_oid_hex_len(repo)
        .map_err(|error| git_err(OPERATION, error))?;
    let is_oid_prefix = (MIN_OID_PREFIX_CHARS..=max_oid_chars).contains(&pattern.len())
        && pattern.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !is_oid_prefix {
        return Ok(None);
    }
    match repo.find_object_by_prefix(pattern, Some(ObjectType::Commit)) {
        Ok(object) => object.peel_to_commit().map(Some).map_err(|error| git_err(OPERATION, error)),
        Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::Ambiguous) => {
            Ok(None)
        }
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

enum Verdict {
    Match,
    Miss,
    Oversized,
}

fn commit_matches(
    repo: &git2::Repository,
    diff: &Diff<'_>,
    request: &HistorySearchRequest,
    pattern: Option<&Regex>,
    checkpoint: &impl Fn() -> Result<(), Error>,
) -> Result<Verdict, Error> {
    for (index, delta) in diff.deltas().enumerate() {
        checkpoint()?;
        if delta.old_file().mode() == git2::FileMode::Commit
            || delta.new_file().mode() == git2::FileMode::Commit
        {
            continue;
        }
        match request.mode {
            HistorySearchMode::Occurrences => {
                let (Some(old), Some(new)) = (
                    blob_bytes(repo, delta.old_file().id())?,
                    blob_bytes(repo, delta.new_file().id())?,
                ) else {
                    return Ok(Verdict::Oversized);
                };
                if count_occurrences(&old, request.pattern.as_bytes())
                    != count_occurrences(&new, request.pattern.as_bytes())
                {
                    return Ok(Verdict::Match);
                }
            }
            HistorySearchMode::ChangedLines => {
                if blob_bytes(repo, delta.old_file().id())?.is_none()
                    || blob_bytes(repo, delta.new_file().id())?.is_none()
                {
                    return Ok(Verdict::Oversized);
                }
                let Some(patch) =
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
                            return Ok(Verdict::Match);
                        }
                    }
                }
            }
        }
    }
    Ok(Verdict::Miss)
}

fn blob_bytes(repo: &git2::Repository, oid: Oid) -> Result<Option<Vec<u8>>, Error> {
    if oid.is_zero() {
        return Ok(Some(Vec::new()));
    }
    let blob = repo.find_blob(oid).map_err(|error| git_err(OPERATION, error))?;
    Ok((blob.size() <= MAX_BLOB_BYTES).then(|| blob.content().to_vec()))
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
