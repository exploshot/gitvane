use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use git2::Repository;
use shared_errors::Error;
use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};

use super::index_file::{Entry, IndexFile};
use super::walk_record::{outside_files, remember, still_holds};
use super::worktree_changes::worktree_changes;
use super::{
    Conventions, GITLINK_MODE, RULE_FILES, STATUS_RUN_DEADLINE, STATUSES_OPERATION,
    untracked_files_mode,
};
use crate::repository::with_read_repository;
use crate::scan_checkpoint::deadline_only;
use crate::validation::is_absent;

pub const MAX_NAMED_STATUS_PATHS: usize = 64;
const SEPARATOR: char = '/';

enum Named {
    Unchanged,
    Removed,
    Tracked(usize),
}

pub fn status_of_named_paths(
    repo_path: &str,
    previous: &RepositoryStatus,
    paths: &BTreeSet<PathBuf>,
) -> Result<Option<RepositoryStatus>, Error> {
    if paths.len() > MAX_NAMED_STATUS_PATHS {
        return Ok(None);
    }
    with_read_repository(repo_path, |repo| merge(repo, previous, paths))
}

fn merge(
    repo: &Repository,
    previous: &RepositoryStatus,
    paths: &BTreeSet<PathBuf>,
) -> Result<Option<RepositoryStatus>, Error> {
    let Some(workdir) = repo.workdir().filter(|_| !crate::own_head::is_borrowed(repo)) else {
        return Ok(None);
    };
    let conventions = Conventions::read(repo)?;
    let index = IndexFile::read(repo)?;
    let needs_walk =
        |entry: &Entry| entry.stage != 0 || entry.intent_to_add || entry.mode == GITLINK_MODE;
    let Some(outside) = outside_files(repo)? else {
        return Ok(None);
    };
    if index.entries.iter().any(needs_walk) || !still_holds(repo, &outside, &previous.entries)? {
        return Ok(None);
    }
    let mut tracked = Vec::new();
    let mut removed = Vec::new();
    for path in paths {
        let name = conventions.repository_name(path.as_os_str().as_bytes().to_vec())?;
        let Ok(name) = std::str::from_utf8(&name) else {
            return Ok(None);
        };
        match classify(workdir, &index, conventions, previous, path, name)? {
            Some(Named::Unchanged) => {}
            Some(Named::Removed) => removed.push(name.to_owned()),
            Some(Named::Tracked(position)) => tracked.push(position),
            None => return Ok(None),
        }
    }
    let checkpoint = deadline_only(STATUS_RUN_DEADLINE, STATUSES_OPERATION);
    let mode = untracked_files_mode(repo)?;
    let changes =
        worktree_changes(repo, workdir, &index, conventions, &mode, Some(&tracked), &checkpoint)?;
    let mut entries = previous.entries.clone();
    entries.retain(|entry| {
        entry.worktree_status != WorkingTreeStatus::Untracked || !removed.contains(&entry.path)
    });
    for position in tracked {
        let change = changes.iter().find(|change| change.entry == position);
        let status = match change {
            Some(change) => change.status,
            None => WorkingTreeStatus::Unmodified,
        };
        let Ok(name) = std::str::from_utf8(&index.entries[position].path) else {
            return Ok(None);
        };
        record(&mut entries, name, status);
    }
    remember(repo, Some(outside), &entries)?;
    Ok(Some(RepositoryStatus { entries, ..previous.clone() }))
}

fn classify(
    workdir: &Path,
    index: &IndexFile,
    conventions: Conventions,
    previous: &RepositoryStatus,
    path: &Path,
    name: &str,
) -> Result<Option<Named>, Error> {
    let rules = path.file_name().and_then(OsStr::to_str);
    if rules.is_some_and(|file| RULE_FILES.contains(&file))
        || crate::path_identity::encode(name.as_bytes()) != name
        || name.as_bytes() != path.as_os_str().as_bytes()
    {
        return Ok(None);
    }
    let present = match std::fs::symlink_metadata(workdir.join(path)) {
        Ok(metadata) if metadata.is_dir() => return Ok(None),
        Ok(_) => true,
        Err(error) if is_absent(&error) => false,
        Err(_) => return Ok(None),
    };
    let below = format!("{name}{SEPARATOR}");
    let is_parent = previous.entries.iter().any(|entry| entry.path.starts_with(&below))
        || !index.under(0..index.entries.len(), below.as_bytes()).is_empty();
    let in_folder_row = previous
        .entries
        .iter()
        .any(|entry| entry.path.ends_with(SEPARATOR) && name.starts_with(&entry.path));
    if is_parent || in_folder_row {
        return Ok(None);
    }
    let position = index.entries.partition_point(|entry| entry.path.as_slice() < name.as_bytes());
    if let Some(entry) = index.entries.get(position)
        && entry.path == name.as_bytes()
    {
        let plain = !entry.skip_worktree && !entry.assume_unchanged;
        return Ok(plain.then_some(Named::Tracked(position)));
    }
    let listed = previous
        .entries
        .iter()
        .any(|entry| entry.worktree_status == WorkingTreeStatus::Untracked && entry.path == name);
    Ok(match (listed, present) {
        (true, true) => Some(Named::Unchanged),
        (true, false) => Some(Named::Removed),
        (false, true) => None,
        (false, false) => {
            let other_case = conventions.ignore_case && {
                let matches = |other: &[u8]| other.eq_ignore_ascii_case(name.as_bytes());
                !name.is_ascii()
                    || index.entries.iter().any(|entry| matches(&entry.path))
                    || previous.entries.iter().any(|entry| matches(entry.path.as_bytes()))
            };
            (!other_case).then_some(Named::Unchanged)
        }
    })
}

fn record(entries: &mut Vec<StatusEntry>, path: &str, status: WorkingTreeStatus) {
    let position = entries.iter().position(|entry| {
        entry.path == path && entry.worktree_status != WorkingTreeStatus::Untracked
    });
    if let Some(position) = position {
        entries[position].worktree_status = status;
        if status == WorkingTreeStatus::Unmodified
            && entries[position].index_status == WorkingTreeStatus::Unmodified
        {
            entries.remove(position);
        }
    } else if status != WorkingTreeStatus::Unmodified {
        let before = entries
            .iter()
            .take_while(|entry| {
                entry.worktree_status != WorkingTreeStatus::Untracked && entry.path.as_str() < path
            })
            .count();
        let entry = StatusEntry {
            path: path.to_owned(),
            orig_path: None,
            index_status: WorkingTreeStatus::Unmodified,
            worktree_status: status,
        };
        entries.insert(before, entry);
    }
}
