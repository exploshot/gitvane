use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use serde::Serialize;
use shared_errors::{Error, StashMutationRefusal};
use shared_types::{
    DiffFileSummary, DiffTarget, StashApplyRequest, StashDropRequest, StashEntry, StashPopRequest,
    StashSaveRequest, StatusEntry, WorkingTreeStatus,
};
use std::collections::BTreeSet;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List stashes";
const SAVE_ABOUT: &str = "Save the working tree to a new stash";
const APPLY_ABOUT: &str = "Apply a stash without removing it";
const POP_ABOUT: &str = "Apply a stash and remove it";
const DROP_ABOUT: &str = "Remove a stash without applying it";
const SHOW_ABOUT: &str = "Show the tracked changes in a stash";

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
const MISSING_DIFF_PATH: &str = "stash diff entry has no path";
const INVALID_STASH_INDEX: &str = "stash index is outside the supported range";
const UNKNOWN_STASH_ID: &str = "stash object ID does not name a listed entry";
const APPLY_RESULT_OPERATION: &str = "applyStash";
const POP_RESULT_OPERATION: &str = "popStash";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppliedStash {
    changed_paths: Vec<StatusEntry>,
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
        #[arg(short, long, value_parser = crate::parse_text)]
        message: Option<String>,
        #[arg(long)]
        include_untracked: bool,
    },
    #[command(about = APPLY_ABOUT)]
    Apply { index: usize },
    #[command(about = POP_ABOUT)]
    Pop { index: usize },
    #[command(about = DROP_ABOUT)]
    Drop { index: usize },
    #[command(about = SHOW_ABOUT)]
    Show {
        #[arg(value_parser = crate::parse_text)]
        entry: String,
        #[arg(short, long)]
        patch: bool,
    },
}

pub async fn run(command: StashCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        StashCommand::List => list(target).await,
        StashCommand::Save { message, include_untracked } => {
            save(target, message, include_untracked).await
        }
        StashCommand::Apply { index } => apply(target, index).await,
        StashCommand::Pop { index } => pop(target, index).await,
        StashCommand::Drop { index } => drop_stash(target, index).await,
        StashCommand::Show { entry, patch } => show(target, &entry, patch).await,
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

async fn apply(target: &Target, index: usize) -> Result<Output, Failure> {
    let entry = resolve_entry(target, &index.to_string(), APPLY_OPERATION).await?;
    let paths = stash_paths(target, &entry).await?;
    let request = StashApplyRequest { index, oid: entry.oid, reinstate_index: false };
    let result = target.mutate(MutationOperation::ApplyStash { request }).await?;
    let MutationResult::ApplyStash(_) = &result else {
        return Err(result_mismatch(APPLY_COMMAND));
    };
    applied_output(target, APPLY_COMMAND, APPLY_RESULT_OPERATION, paths).await
}

async fn pop(target: &Target, index: usize) -> Result<Output, Failure> {
    let entry = resolve_entry(target, &index.to_string(), POP_OPERATION).await?;
    let paths = stash_paths(target, &entry).await?;
    let request = StashPopRequest { index, oid: entry.oid, reinstate_index: false };
    let result = target.mutate(MutationOperation::PopStash { request }).await?;
    let MutationResult::PopStash(_) = &result else {
        return Err(result_mismatch(POP_COMMAND));
    };
    applied_output(target, POP_COMMAND, POP_RESULT_OPERATION, paths).await
}

async fn show(target: &Target, reference: &str, patch: bool) -> Result<Output, Failure> {
    let entry = resolve_entry(target, reference, SHOW_OPERATION).await?;
    let diff_target = DiffTarget::TreeToTree { old_sha: entry.parent_oid, new_sha: entry.oid };
    if patch {
        let result = target.read(ReadOperation::Diff { target: diff_target }).await?;
        let ReadResult::Diff(files) = &result else {
            return Err(result_mismatch(SHOW_COMMAND));
        };
        let text = if files.is_empty() { String::new() } else { views::diff_patch(files) };
        return Output::new(SHOW_COMMAND, &result, text);
    }
    let result = target
        .read(ReadOperation::DiffStats {
            target: diff_target,
            paths: Vec::new(),
            tracked_only: true,
        })
        .await?;
    let ReadResult::DiffStats(stats) = &result else {
        return Err(result_mismatch(SHOW_COMMAND));
    };
    Output::new(SHOW_COMMAND, &result, views::diff_stats(stats))
}

async fn stash_paths(target: &Target, entry: &StashEntry) -> Result<BTreeSet<String>, Failure> {
    let mut paths = BTreeSet::new();
    let tracked =
        DiffTarget::TreeToTree { old_sha: entry.parent_oid.clone(), new_sha: entry.oid.clone() };
    collect_paths(target, tracked, &mut paths).await?;
    if let Some(oid) = &entry.untracked_parent_oid {
        collect_paths(target, DiffTarget::EmptyTreeToTree { new_sha: oid.clone() }, &mut paths)
            .await?;
    }
    Ok(paths)
}

async fn collect_paths(
    target: &Target,
    diff_target: DiffTarget,
    paths: &mut BTreeSet<String>,
) -> Result<(), Failure> {
    let result =
        target.read(ReadOperation::DiffFiles { target: diff_target, tracked_only: true }).await?;
    let ReadResult::DiffFiles(files) = result else {
        return Err(result_mismatch(APPLY_COMMAND));
    };
    for file in files {
        paths.insert(diff_path(&file)?.to_owned());
    }
    Ok(())
}

fn diff_path(file: &DiffFileSummary) -> Result<&str, Failure> {
    file.new_path
        .as_deref()
        .or(file.old_path.as_deref())
        .ok_or_else(|| Error::Diff { detail: MISSING_DIFF_PATH.to_owned() }.into())
}

async fn applied_output(
    target: &Target,
    command: &'static str,
    operation: &'static str,
    paths: BTreeSet<String>,
) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Status {}).await?;
    let ReadResult::Status(status) = result else {
        return Err(result_mismatch(command));
    };
    let changed_paths = paths
        .into_iter()
        .map(|path| match status.entries.iter().find(|entry| entry.path == path) {
            Some(entry) => entry.clone(),
            None => StatusEntry {
                path,
                orig_path: None,
                index_status: WorkingTreeStatus::Unmodified,
                worktree_status: WorkingTreeStatus::Unmodified,
            },
        })
        .collect();
    let report = AppliedStash { changed_paths };
    let text = views::stash_applied(&report.changed_paths);
    Output::new(command, &OperationResult { operation, data: report }, text)
}

async fn drop_stash(target: &Target, index: usize) -> Result<Output, Failure> {
    let entry = resolve_entry(target, &index.to_string(), DROP_OPERATION).await?;
    let request = StashDropRequest { index, oid: entry.oid };
    let result = target.mutate(MutationOperation::DropStash { request }).await?;
    let MutationResult::DropStash(listing) = &result else {
        return Err(result_mismatch(DROP_COMMAND));
    };
    Output::new(DROP_COMMAND, &result, views::stashes(listing))
}

async fn resolve_entry(
    target: &Target,
    reference: &str,
    operation: &'static str,
) -> Result<StashEntry, Failure> {
    let result = target.read(ReadOperation::Stashes {}).await?;
    let ReadResult::Stashes(listing) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    let entry = if let Some(entry) = listing.entries.iter().find(|entry| entry.oid == reference) {
        entry
    } else if reference.bytes().all(|byte| byte.is_ascii_digit()) {
        let index = reference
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
