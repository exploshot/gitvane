use git2::{Delta, Patch};
use shared_errors::Error;
use shared_types::{ChangedFileRanges, ChangedLineRange, WorktreeChangedRanges};

use crate::diff::workdir_diff_with_untracked;
use crate::repository::{git_err, open_repository};
use crate::validation::validated_index_entry_path;

pub const MAX_OVERLAP_FILES: usize = 256;
pub const MAX_OVERLAP_RANGES_PER_FILE: usize = 128;
const RANGE_SPAN: u32 = 1;
const DIFF_ENCODING_FAILURE: &str = "overlap diff cannot be encoded";
const DIFF_BUDGET_OVERFLOW: &str = "overlap diff byte count overflow";

pub enum BoundedChangedRanges {
    Complete { files: WorktreeChangedRanges, bytes: usize },
    Truncated,
}

pub fn changed_ranges(worktree_path: &str, base_ref: &str) -> Result<WorktreeChangedRanges, Error> {
    match changed_ranges_bounded(worktree_path, base_ref, usize::MAX)? {
        BoundedChangedRanges::Complete { files, .. } => Ok(files),
        BoundedChangedRanges::Truncated => {
            Err(Error::Diff { detail: DIFF_BUDGET_OVERFLOW.to_owned() })
        }
    }
}

pub fn changed_ranges_bounded(
    worktree_path: &str,
    base_ref: &str,
    max_bytes: usize,
) -> Result<BoundedChangedRanges, Error> {
    let repository = open_repository(worktree_path)?;
    let target = repository
        .revparse_single(base_ref)
        .map_err(|error| git_err("overlap_base", error))?
        .peel_to_commit()
        .map_err(|error| git_err("overlap_base_commit", error))?;
    let diff = workdir_diff_with_untracked(&repository, &target.id().to_string(), true)?;
    let mut changed = Vec::new();
    let mut bytes =
        encoded_bytes(&WorktreeChangedRanges { files: Vec::new(), files_truncated: false })?;
    if bytes > max_bytes {
        return Ok(BoundedChangedRanges::Truncated);
    }
    let mut files_truncated = false;
    for (position, delta) in diff.deltas().enumerate() {
        if changed.len() >= MAX_OVERLAP_FILES {
            files_truncated = true;
            break;
        }
        let old_path = delta.old_file().path_bytes().map(crate::path_identity::encode);
        let new_path = delta.new_file().path_bytes().map(crate::path_identity::encode);
        let path = match delta.status() {
            Delta::Deleted => old_path.as_ref(),
            _ => new_path.as_ref().or(old_path.as_ref()),
        }
        .ok_or_else(|| Error::Diff { detail: "WIP file has no path".to_owned() })?;
        validated_index_entry_path(&repository, path)?;
        let patch = if matches!(delta.status(), Delta::Deleted | Delta::Renamed) {
            None
        } else {
            Patch::from_diff(&diff, position).map_err(|error| git_err("overlap_patch", error))?
        };
        let binary = patch.as_ref().is_some_and(|patch| {
            patch.delta().old_file().is_binary() || patch.delta().new_file().is_binary()
        }) || delta.old_file().is_binary()
            || delta.new_file().is_binary();
        let whole_file = matches!(delta.status(), Delta::Deleted | Delta::Renamed) || binary;
        let mut ranges = Vec::new();
        let mut ranges_truncated = false;
        if !whole_file {
            if let Some(patch) = patch {
                'hunks: for hunk_index in 0..patch.num_hunks() {
                    let (hunk, line_count) =
                        patch.hunk(hunk_index).map_err(|error| git_err("overlap_hunk", error))?;
                    let mut old_cursor = if hunk.old_lines() == 0 {
                        hunk.old_start()
                    } else {
                        hunk.old_start().saturating_sub(RANGE_SPAN)
                    };
                    for line_index in 0..line_count {
                        let line = patch
                            .line_in_hunk(hunk_index, line_index)
                            .map_err(|error| git_err("overlap_line", error))?;
                        let range = match line.origin() {
                            ' ' => {
                                old_cursor =
                                    old_cursor.checked_add(RANGE_SPAN).ok_or_else(|| {
                                        Error::Diff {
                                            detail: "WIP line number exceeds the supported range"
                                                .to_owned(),
                                        }
                                    })?;
                                continue;
                            }
                            '-' => {
                                old_cursor =
                                    old_cursor.checked_add(RANGE_SPAN).ok_or_else(|| {
                                        Error::Diff {
                                            detail: "WIP line number exceeds the supported range"
                                                .to_owned(),
                                        }
                                    })?;
                                ChangedLineRange {
                                    start: old_cursor,
                                    end: old_cursor.checked_add(RANGE_SPAN).ok_or_else(|| {
                                        Error::Diff {
                                            detail: "WIP line number exceeds the supported range"
                                                .to_owned(),
                                        }
                                    })?,
                                }
                            }
                            '+' => ChangedLineRange { start: old_cursor, end: old_cursor },
                            _ => continue,
                        };
                        if ranges.last().is_some_and(|previous: &ChangedLineRange| {
                            previous.start == range.start && previous.end == range.end
                        }) {
                            continue;
                        }
                        if ranges.len() >= MAX_OVERLAP_RANGES_PER_FILE {
                            ranges_truncated = true;
                            break 'hunks;
                        }
                        ranges.push(range);
                    }
                }
            }
        }
        let file = ChangedFileRanges {
            path: path.clone(),
            ranges: ranges.clone(),
            whole_file,
            ranges_truncated,
        };
        bytes = next_bytes(bytes, &file, !changed.is_empty())?;
        if bytes > max_bytes {
            return Ok(BoundedChangedRanges::Truncated);
        }
        changed.push(file);
        if delta.status() == Delta::Renamed {
            if let Some(old_path) = old_path.as_ref().filter(|old_path| *old_path != path).cloned()
            {
                if changed.len() >= MAX_OVERLAP_FILES {
                    files_truncated = true;
                    break;
                }
                validated_index_entry_path(&repository, &old_path)?;
                let file =
                    ChangedFileRanges { path: old_path, ranges, whole_file, ranges_truncated };
                bytes = next_bytes(bytes, &file, !changed.is_empty())?;
                if bytes > max_bytes {
                    return Ok(BoundedChangedRanges::Truncated);
                }
                changed.push(file);
            }
        }
    }
    Ok(BoundedChangedRanges::Complete {
        files: WorktreeChangedRanges { files: changed, files_truncated },
        bytes,
    })
}

fn encoded_bytes(value: &impl serde::Serialize) -> Result<usize, Error> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|_| Error::Diff { detail: DIFF_ENCODING_FAILURE.to_owned() })
}

fn next_bytes(bytes: usize, file: &ChangedFileRanges, has_previous: bool) -> Result<usize, Error> {
    bytes
        .checked_add(encoded_bytes(file)?)
        .and_then(|total| total.checked_add(usize::from(has_previous)))
        .ok_or_else(|| Error::Diff { detail: DIFF_BUDGET_OVERFLOW.to_owned() })
}
