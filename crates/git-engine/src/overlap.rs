use shared_errors::Error;
use shared_types::{ChangedFileRanges, ChangedLineRange, DiffLineOrigin, WorktreeChangedRanges};

use crate::repository::open_repository;
use crate::validation::validated_index_entry_path;

pub const MAX_OVERLAP_FILES: usize = 256;
pub const MAX_OVERLAP_RANGES_PER_FILE: usize = 128;

pub fn changed_ranges(
    worktree_path: &str,
    target_ref: &str,
) -> Result<WorktreeChangedRanges, Error> {
    let repository = open_repository(worktree_path)?;
    let files = crate::get_worktree_wip_diff(worktree_path, target_ref)?;
    let files_truncated = files.len() > MAX_OVERLAP_FILES;
    let mut changed = Vec::with_capacity(files.len().min(MAX_OVERLAP_FILES));
    for file in files.into_iter().take(MAX_OVERLAP_FILES) {
        let path = file
            .new_path
            .or(file.old_path)
            .ok_or_else(|| Error::Diff { detail: "WIP file has no path".to_owned() })?;
        validated_index_entry_path(&repository, &path)?;
        if file.binary {
            changed.push(ChangedFileRanges {
                path,
                ranges: Vec::new(),
                whole_file: true,
                ranges_truncated: false,
            });
            continue;
        }
        let mut ranges = Vec::new();
        for hunk in file.hunks {
            let mut has_addition = false;
            for line in hunk.lines {
                if line.origin == DiffLineOrigin::Addition {
                    let number = line.new_lineno.ok_or_else(|| Error::Diff {
                        detail: "added WIP line has no new line number".to_owned(),
                    })?;
                    let end = number.checked_add(1).ok_or_else(|| Error::Diff {
                        detail: "WIP line number exceeds the supported range".to_owned(),
                    })?;
                    ranges.push(ChangedLineRange { start: number, end });
                    has_addition = true;
                }
            }
            if !has_addition {
                let start = hunk.new_start.max(1);
                let end = start.checked_add(1).ok_or_else(|| Error::Diff {
                    detail: "WIP line number exceeds the supported range".to_owned(),
                })?;
                ranges.push(ChangedLineRange { start, end });
            }
        }
        ranges.sort_by_key(|range| (range.start, range.end));
        let mut merged: Vec<ChangedLineRange> = Vec::new();
        for range in ranges {
            if let Some(last) = merged.last_mut() {
                if range.start <= last.end {
                    last.end = last.end.max(range.end);
                    continue;
                }
            }
            merged.push(range);
        }
        let ranges_truncated = merged.len() > MAX_OVERLAP_RANGES_PER_FILE;
        merged.truncate(MAX_OVERLAP_RANGES_PER_FILE);
        changed.push(ChangedFileRanges {
            path,
            ranges: merged,
            whole_file: false,
            ranges_truncated,
        });
    }
    Ok(WorktreeChangedRanges { files: changed, files_truncated })
}
