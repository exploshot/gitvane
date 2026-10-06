use git2::{Delta, Patch};
use shared_errors::Error;
use shared_types::{ChangedFileRanges, ChangedLineRange, WorktreeChangedRanges};

use crate::diff::workdir_diff_with_untracked;
use crate::repository::{git_err, open_repository};
use crate::validation::validated_index_entry_path;

pub const MAX_OVERLAP_FILES: usize = 256;
pub const MAX_OVERLAP_RANGES_PER_FILE: usize = 128;
const FIRST_LINE: u32 = 1;
const RANGE_SPAN: u32 = 1;

pub fn changed_ranges(worktree_path: &str, base_ref: &str) -> Result<WorktreeChangedRanges, Error> {
    let repository = open_repository(worktree_path)?;
    let target = repository
        .revparse_single(base_ref)
        .map_err(|error| git_err("overlap_base", error))?
        .peel_to_commit()
        .map_err(|error| git_err("overlap_base_commit", error))?;
    let diff = workdir_diff_with_untracked(&repository, &target.id().to_string(), true)?;
    let mut changed = Vec::new();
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
                for hunk_index in 0..patch.num_hunks() {
                    if ranges.len() >= MAX_OVERLAP_RANGES_PER_FILE {
                        ranges_truncated = true;
                        break;
                    }
                    let (hunk, _) =
                        patch.hunk(hunk_index).map_err(|error| git_err("overlap_hunk", error))?;
                    let start = hunk.old_start().max(FIRST_LINE);
                    let end =
                        start.checked_add(hunk.old_lines().max(RANGE_SPAN)).ok_or_else(|| {
                            Error::Diff {
                                detail: "WIP line number exceeds the supported range".to_owned(),
                            }
                        })?;
                    ranges.push(ChangedLineRange { start, end });
                }
            }
        }
        changed.push(ChangedFileRanges {
            path: path.clone(),
            ranges: ranges.clone(),
            whole_file,
            ranges_truncated,
        });
        if delta.status() == Delta::Renamed {
            if let Some(old_path) = old_path.filter(|old_path| old_path != path) {
                if changed.len() >= MAX_OVERLAP_FILES {
                    files_truncated = true;
                    break;
                }
                validated_index_entry_path(&repository, &old_path)?;
                changed.push(ChangedFileRanges {
                    path: old_path,
                    ranges,
                    whole_file,
                    ranges_truncated,
                });
            }
        }
    }
    Ok(WorktreeChangedRanges { files: changed, files_truncated })
}
