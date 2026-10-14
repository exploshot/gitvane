use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use git_engine::{MAX_STATUS_SNAPSHOT_PATHS, StatusIdentity, StatusSnapshot};
use serde::Serialize;
use shared_errors::{Error, StashMutationRefusal};
use shared_types::{
    DiffFile, DiffFileStats, DiffTarget, StashApplyRequest, StashDropRequest, StashEntry,
    StashPopRequest, StashSaveRequest, StatusEntry,
};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List stashes";
const SAVE_ABOUT: &str = "Save the working tree to a new stash";
const APPLY_ABOUT: &str = "Apply a stash without removing it";
const POP_ABOUT: &str = "Apply a stash and remove it";
const DROP_ABOUT: &str = "Remove a stash without applying it";
const SHOW_ABOUT: &str = "Show changes in a stash";

const LIST_COMMAND: &str = "stash.list";
const SAVE_COMMAND: &str = "stash.save";
const APPLY_COMMAND: &str = "stash.apply";
const POP_COMMAND: &str = "stash.pop";
const DROP_COMMAND: &str = "stash.drop";
const SHOW_COMMAND: &str = "stash.show";

const APPLY_OPERATION: &str = "stash_apply";
const POP_OPERATION: &str = "stash_pop";
const DROP_OPERATION: &str = "stash_drop";
const SHOW_OPERATION: &str = "stash_show";
const INVALID_STASH_INDEX: &str = "stash index is outside the supported range";
const UNKNOWN_STASH_ID: &str = "stash object ID does not name a listed entry";
const APPLY_RESULT_OPERATION: &str = "applyStash";
const POP_RESULT_OPERATION: &str = "popStash";
const SHOW_RESULT_OPERATION: &str = "stashShow";
const LATEST_STASH_INDEX: &str = "0";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppliedStash {
    changed_paths: Vec<StatusEntry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShownStash {
    stats: Vec<DiffFileStats>,
    files: Vec<DiffFile>,
}

#[derive(Serialize)]
struct OperationResult<T> {
    operation: &'static str,
    data: T,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum StashCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = SAVE_ABOUT)]
    Save {
        #[arg(help = "Message for the new stash", short, long, value_parser = crate::parse_text)]
        message: Option<String>,
        #[arg(help = "Include untracked files in the stash", long)]
        include_untracked: bool,
    },
    #[command(about = APPLY_ABOUT)]
    Apply {
        #[arg(help = "Stash index or reference (defaults to latest)", value_parser = crate::parse_text)]
        entry: Option<String>,
    },
    #[command(about = POP_ABOUT)]
    Pop {
        #[arg(help = "Stash index or reference (defaults to latest)", value_parser = crate::parse_text)]
        entry: Option<String>,
    },
    #[command(about = DROP_ABOUT)]
    Drop {
        #[arg(help = "Stash index or reference (defaults to latest)", value_parser = crate::parse_text)]
        entry: Option<String>,
    },
    #[command(about = SHOW_ABOUT)]
    Show {
        #[arg(help = "Stash index or object ID (defaults to latest)", value_parser = crate::parse_text)]
        entry: Option<String>,
        #[arg(help = "Show the stash as a patch", short, long)]
        patch: bool,
        #[arg(help = "Show changed-file statistics", long)]
        stat: bool,
        #[arg(help = "Include untracked files in the output", long)]
        include_untracked: bool,
    },
}

pub async fn run(command: StashCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        StashCommand::List => list(target).await,
        StashCommand::Save { message, include_untracked } => {
            save(target, message, include_untracked).await
        }
        StashCommand::Apply { entry } => apply(target, entry.as_deref()).await,
        StashCommand::Pop { entry } => pop(target, entry.as_deref()).await,
        StashCommand::Drop { entry } => drop_stash(target, entry.as_deref()).await,
        StashCommand::Show { entry, patch, stat, include_untracked } => {
            show(target, entry.as_deref(), patch, stat, include_untracked).await
        }
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Stashes {}).await?;
    let ReadResult::Stashes(listing) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    Output::new(LIST_COMMAND, &result, views::stashes(listing))
}

async fn save(
    target: &Target,
    message: Option<String>,
    include_untracked: bool,
) -> Result<Output, Failure> {
    let request = StashSaveRequest { message, include_untracked, keep_index: false };
    let result = target.mutate(MutationOperation::SaveStash { request }).await?;
    let MutationResult::SaveStash(entry) = &result else {
        return Err(result_mismatch(SAVE_COMMAND));
    };
    Output::new(SAVE_COMMAND, &result, views::stash_saved(entry))
}

async fn apply(target: &Target, reference: Option<&str>) -> Result<Output, Failure> {
    let entry = resolve_entry(target, reference, APPLY_OPERATION).await?;
    let paths = stash_paths(target, &entry, APPLY_COMMAND).await?;
    let before = status_snapshot(target, &paths, APPLY_COMMAND).await?;
    let request = StashApplyRequest { index: entry.index, oid: entry.oid, reinstate_index: false };
    let result = target.mutate(MutationOperation::ApplyStash { request }).await?;
    let MutationResult::ApplyStash(_) = &result else {
        return Err(result_mismatch(APPLY_COMMAND));
    };
    applied_output(target, APPLY_COMMAND, APPLY_RESULT_OPERATION, &before, &paths).await
}

async fn pop(target: &Target, reference: Option<&str>) -> Result<Output, Failure> {
    let entry = resolve_entry(target, reference, POP_OPERATION).await?;
    let paths = stash_paths(target, &entry, POP_COMMAND).await?;
    let before = status_snapshot(target, &paths, POP_COMMAND).await?;
    let request = StashPopRequest { index: entry.index, oid: entry.oid, reinstate_index: false };
    let result = target.mutate(MutationOperation::PopStash { request }).await?;
    let MutationResult::PopStash(_) = &result else {
        return Err(result_mismatch(POP_COMMAND));
    };
    applied_output(target, POP_COMMAND, POP_RESULT_OPERATION, &before, &paths).await
}

async fn stash_paths(
    target: &Target,
    entry: &StashEntry,
    command: &'static str,
) -> Result<Vec<String>, Failure> {
    let mut targets = vec![DiffTarget::TreeToTree {
        old_sha: entry.parent_oid.clone(),
        new_sha: entry.oid.clone(),
    }];
    if let Some(oid) = &entry.untracked_parent_oid {
        targets.push(DiffTarget::EmptyTreeToTree { new_sha: oid.clone() });
    }
    let mut paths = BTreeSet::new();
    for diff_target in targets {
        let result = target
            .read(ReadOperation::DiffFiles { target: diff_target, tracked_only: true })
            .await?;
        let ReadResult::DiffFiles(files) = result else {
            return Err(result_mismatch(command));
        };
        for file in files {
            if file.old_path.is_none() && file.new_path.is_none() {
                return Err(result_mismatch(command));
            }
            paths.extend(file.old_path);
            paths.extend(file.new_path);
        }
    }
    Ok(paths.into_iter().collect())
}

async fn show(
    target: &Target,
    reference: Option<&str>,
    patch: bool,
    stat: bool,
    include_untracked: bool,
) -> Result<Output, Failure> {
    let config_result = target.read(ReadOperation::StashShowConfig {}).await?;
    let ReadResult::StashShowConfig(config) = config_result else {
        return Err(result_mismatch(SHOW_COMMAND));
    };
    let entry = resolve_entry(target, reference, SHOW_OPERATION).await?;
    let (show_stat, show_patch) =
        if stat || patch { (stat, patch) } else { (config.stat, config.patch) };
    let untracked_oid = if include_untracked || config.include_untracked {
        entry.untracked_parent_oid
    } else {
        None
    };
    let mut targets = vec![DiffTarget::TreeToTree {
        old_sha: entry.parent_oid.clone(),
        new_sha: entry.oid.clone(),
    }];
    if let Some(oid) = &untracked_oid {
        targets.push(DiffTarget::EmptyTreeToTree { new_sha: oid.clone() });
    }
    let mut stats = Vec::new();
    let mut files = Vec::new();
    let mut text = String::new();
    if show_stat {
        for diff_target in &targets {
            let result = target
                .read(ReadOperation::DiffStats {
                    target: diff_target.clone(),
                    paths: Vec::new(),
                    tracked_only: true,
                })
                .await?;
            let ReadResult::DiffStats(entries) = result else {
                return Err(result_mismatch(SHOW_COMMAND));
            };
            stats.extend(entries);
        }
        stats.sort_by(|left, right| compare_paths(stat_path(left), stat_path(right)));
        text.push_str(&views::diff_stats(&stats));
    }
    if show_patch {
        if show_stat && !text.is_empty() {
            text.push('\n');
        }
        let result = target
            .read(ReadOperation::StashShowPatch {
                old_sha: Some(entry.parent_oid),
                new_sha: entry.oid,
                untracked_sha: untracked_oid,
            })
            .await?;
        let ReadResult::StashShowPatch(patch_text) = result else {
            return Err(result_mismatch(SHOW_COMMAND));
        };
        text.push_str(&patch_text);
        for diff_target in &targets {
            let result = target
                .read_diff_with_progress(ReadOperation::Diff { target: diff_target.clone() })
                .await?;
            let ReadResult::Diff(entries) = result else {
                return Err(result_mismatch(SHOW_COMMAND));
            };
            files.extend(entries);
        }
        files.sort_by(|left, right| {
            compare_paths(
                left.new_path.as_deref().or(left.old_path.as_deref()),
                right.new_path.as_deref().or(right.old_path.as_deref()),
            )
        });
    }
    match (show_stat, show_patch) {
        (true, false) => Output::new(SHOW_COMMAND, &ReadResult::DiffStats(stats), text),
        (false, true) => Output::new(SHOW_COMMAND, &ReadResult::Diff(files), text),
        _ => Output::new(
            SHOW_COMMAND,
            &OperationResult {
                operation: SHOW_RESULT_OPERATION,
                data: ShownStash { stats, files },
            },
            text,
        ),
    }
}

fn stat_path(entry: &DiffFileStats) -> Option<&str> {
    match entry {
        DiffFileStats::Ready { path, .. } | DiffFileStats::Unavailable { path, .. } => Some(path),
        DiffFileStats::Truncated { .. } => None,
    }
}

fn compare_paths(left: Option<&str>, right: Option<&str>) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => left.cmp(right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

async fn applied_output(
    target: &Target,
    command: &'static str,
    operation: &'static str,
    before: &StatusSnapshot,
    paths: &[String],
) -> Result<Output, Failure> {
    let after = status_snapshot(target, paths, command).await?;
    let mut changed_paths = Vec::new();
    for entry in
        after.status.entries.into_iter().filter(|entry| paths.binary_search(&entry.path).is_ok())
    {
        let current_identity = identity(&after.identities, &entry.path, command)?;
        let changed =
            match before.status.entries.iter().find(|previous| previous.path == entry.path) {
                Some(previous) => {
                    let previous_identity = identity(&before.identities, &entry.path, command)?;
                    !same_status(previous, &entry)
                        || !same_identity(previous_identity, current_identity)
                }
                None => true,
            };
        if changed {
            changed_paths.push(entry);
        }
    }
    let report = AppliedStash { changed_paths };
    let text = views::stash_applied(&report.changed_paths);
    Output::new(command, &OperationResult { operation, data: report }, text)
}

async fn status_snapshot(
    target: &Target,
    paths: &[String],
    command: &'static str,
) -> Result<StatusSnapshot, Failure> {
    let first_end = paths.len().min(MAX_STATUS_SNAPSHOT_PATHS);
    let mut snapshot = status_snapshot_chunk(target, &paths[..first_end], command).await?;
    for chunk in paths[first_end..].chunks(MAX_STATUS_SNAPSHOT_PATHS) {
        let next = status_snapshot_chunk(target, chunk, command).await?;
        snapshot.identities.extend(next.identities);
    }
    Ok(snapshot)
}

async fn status_snapshot_chunk(
    target: &Target,
    paths: &[String],
    command: &'static str,
) -> Result<StatusSnapshot, Failure> {
    let result = target.read(ReadOperation::StatusSnapshot { paths: paths.to_vec() }).await?;
    let ReadResult::StatusSnapshot(snapshot) = result else {
        return Err(result_mismatch(command));
    };
    Ok(snapshot)
}

fn identity<'a>(
    identities: &'a [StatusIdentity],
    path: &str,
    command: &'static str,
) -> Result<&'a StatusIdentity, Failure> {
    identities.iter().find(|identity| identity.path == path).ok_or_else(|| result_mismatch(command))
}

fn same_identity(before: &StatusIdentity, after: &StatusIdentity) -> bool {
    before.index_oid == after.index_oid
        && before.index_mode == after.index_mode
        && before.workdir_oid == after.workdir_oid
}

fn same_status(before: &StatusEntry, after: &StatusEntry) -> bool {
    before.orig_path == after.orig_path
        && std::mem::discriminant(&before.index_status)
            == std::mem::discriminant(&after.index_status)
        && std::mem::discriminant(&before.worktree_status)
            == std::mem::discriminant(&after.worktree_status)
}

async fn drop_stash(target: &Target, reference: Option<&str>) -> Result<Output, Failure> {
    let entry = resolve_entry(target, reference, DROP_OPERATION).await?;
    let request = StashDropRequest { index: entry.index, oid: entry.oid };
    let result = target.mutate(MutationOperation::DropStash { request }).await?;
    let MutationResult::DropStash(listing) = &result else {
        return Err(result_mismatch(DROP_COMMAND));
    };
    Output::new(DROP_COMMAND, &result, views::stashes(listing))
}

async fn resolve_entry(
    target: &Target,
    reference: Option<&str>,
    operation: &'static str,
) -> Result<StashEntry, Failure> {
    let reference = match reference {
        Some(value) => value,
        None => LATEST_STASH_INDEX,
    };
    let result = target.read(ReadOperation::Stashes {}).await?;
    let ReadResult::Stashes(listing) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    let index_reference = match reference.strip_prefix("stash@{") {
        Some(suffix) => suffix
            .strip_suffix('}')
            .ok_or(Error::Validation { reason: UNKNOWN_STASH_ID.to_owned() })?,
        None => reference,
    };
    let entry = if let Some(entry) = listing.entries.iter().find(|entry| entry.oid == reference) {
        entry
    } else if !index_reference.is_empty()
        && index_reference.bytes().all(|byte| byte.is_ascii_digit())
    {
        let index = index_reference
            .parse::<usize>()
            .map_err(|_| Error::Validation { reason: INVALID_STASH_INDEX.to_owned() })?;
        listing.entries.iter().find(|entry| entry.index == index).ok_or(
            Error::StashMutationRefused {
                operation,
                reason: StashMutationRefusal::IndexOutOfRange {
                    index,
                    count: listing.entries.len(),
                },
            },
        )?
    } else {
        return Err(Error::Validation { reason: UNKNOWN_STASH_ID.to_owned() }.into());
    };
    Ok(entry.clone())
}
