use crate::parse_text;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Args;
use git_engine::{StagePathspecOutcome, StagePathspecWarning};
use shared_errors::Error;
use shared_types::{DiffFile, DiffTarget, HunkSelection, WorkingTreeStatus};
use std::future::Future;
use workspace_runtime::hunk_id::{parse_hunk_id, resolve_refreshed_selection, resolve_selection};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const STAGE_COMMAND: &str = "stage";
const UNSTAGE_COMMAND: &str = "unstage";
const RESTORE_COMMAND: &str = "restore";
const RESTORED: &str = "Restored";
const RESTORE_CONFIRM_REQUIRED: &str = "restore discards working-tree changes and requires --yes";
pub const RESTORE_CONFIRM_HELP: &str = "Confirm discarding the working-tree changes";
pub const PATH_HELP: &str = "File path relative to the current directory";
pub const ALL_HELP: &str = "Stage the whole worktree, like . from the repository root";
const HUNK_HELP: &str = "Digest-checked hunk id from gv diff --hunks";
pub const UPDATE_HELP: &str = "Stage modifications and deletions of tracked files only";
pub const FORCE_HELP: &str = "Stage the path even if ignored by .gitignore";
pub const INTENT_TO_ADD_HELP: &str =
    "Record an untracked path in the index without staging its content";
pub const EXACT_HELP: &str = "Treat one path as a literal file name";
const EXACT_PATH_REQUIRED: &str = "--exact requires exactly one path";
const STAGE_PATHSPEC_UNMATCHED_CODE: &str = "stage_pathspec_unmatched";
const STALE_SELECTION_CODE: &str = "stale_hunk_selection";
const EMBEDDED_REPOSITORY_WARNING: &str = "adding embedded git repository";

#[derive(Debug, Args, PartialEq, Eq)]
#[group(required = true, multiple = false)]
pub struct PathsArgs {
    #[arg(value_name = "PATH", help = PATH_HELP, value_parser = parse_text)]
    pub paths: Vec<String>,
    #[arg(long, value_name = "ID", help = HUNK_HELP, conflicts_with = "paths", value_parser = parse_text)]
    pub hunk: Option<String>,
}

#[derive(Debug, serde::Serialize)]
struct StageOutcome {
    paths: Vec<String>,
}

pub async fn stage(
    args: PathsArgs,
    all: bool,
    update: bool,
    exact: bool,
    force: bool,
    intent_to_add: bool,
    target: &Target,
) -> Result<Output, Failure> {
    let PathsArgs { paths, hunk } = args;
    if update {
        return stage_tracked(target).await;
    }
    if intent_to_add {
        return mark_intent_to_add(&paths, target).await;
    }
    if let Some(id) = hunk {
        return apply_hunk(id, target, false).await;
    }
    if exact {
        return apply_exact(&paths, target, false).await;
    }
    let pathspecs = if all {
        vec![String::new()]
    } else {
        paths.iter().map(|path| target.path_argument(path)).collect::<Result<Vec<_>, _>>()?
    };
    let outcome = stage_pathspecs(pathspecs, force, target).await?;
    let text = views::staged(&outcome.paths);
    let warning = outcome
        .warnings
        .iter()
        .map(|warning| match warning {
            StagePathspecWarning::EmbeddedRepository { path } => {
                format!("{EMBEDDED_REPOSITORY_WARNING}: {path}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let warning = if warning.is_empty() { None } else { Some(warning) };
    Ok(Output::new(STAGE_COMMAND, &outcome, text)?.with_warning(warning))
}

async fn mark_intent_to_add(paths: &[String], target: &Target) -> Result<Output, Failure> {
    apply_to_paths(
        STAGE_COMMAND,
        paths,
        target,
        |paths| MutationOperation::IntentToAddPaths { paths },
        |result| match result {
            MutationResult::IntentToAddPaths(paths) => Some(paths),
            _ => None,
        },
        views::intent_to_add,
    )
    .await
}

async fn stage_tracked(target: &Target) -> Result<Output, Failure> {
    let ReadResult::Status(status) = target.read(ReadOperation::Status {}).await? else {
        return Err(crate::reply::result_mismatch(STAGE_COMMAND));
    };
    let paths: Vec<String> = status
        .entries
        .into_iter()
        .filter(|entry| {
            !entry.is_conflicted()
                && matches!(
                    entry.worktree_status,
                    WorkingTreeStatus::Modified
                        | WorkingTreeStatus::Deleted
                        | WorkingTreeStatus::TypeChanged
                )
        })
        .map(|entry| entry.path)
        .collect();
    for path in &paths {
        let staged = target.mutate(MutationOperation::StageFile { path: path.clone() }).await?;
        let MutationResult::StageFile(()) = staged else {
            return Err(crate::reply::result_mismatch(STAGE_COMMAND));
        };
    }
    let text = views::staged(&paths);
    Output::new(STAGE_COMMAND, &StageOutcome { paths }, text)
}

async fn stage_pathspecs(
    pathspecs: Vec<String>,
    force: bool,
    target: &Target,
) -> Result<StagePathspecOutcome, Failure> {
    let result =
        target.mutate(MutationOperation::StagePathspec { paths: pathspecs, force }).await?;
    let MutationResult::StagePathspec(touched) = result else {
        return Err(crate::reply::result_mismatch(STAGE_COMMAND));
    };
    Ok(touched)
}

pub async fn unstage(args: PathsArgs, exact: bool, target: &Target) -> Result<Output, Failure> {
    let PathsArgs { paths, hunk } = args;
    if let Some(id) = hunk {
        return apply_hunk(id, target, true).await;
    }
    if exact {
        return apply_exact(&paths, target, true).await;
    }
    unstage_paths(UNSTAGE_COMMAND, &paths, target).await
}

pub async fn unstage_paths(
    command: &'static str,
    paths: &[String],
    target: &Target,
) -> Result<Output, Failure> {
    apply_to_paths(
        command,
        paths,
        target,
        |paths| MutationOperation::UnstagePaths { paths },
        |result| match result {
            MutationResult::UnstagePaths(paths) => Some(paths),
            _ => None,
        },
        views::unstaged,
    )
    .await
}

async fn apply_to_paths(
    command: &'static str,
    paths: &[String],
    target: &Target,
    operation: fn(Vec<String>) -> MutationOperation,
    extract: fn(MutationResult) -> Option<Vec<String>>,
    render: fn(&[String]) -> String,
) -> Result<Output, Failure> {
    let paths =
        paths.iter().map(|path| target.path_argument(path)).collect::<Result<Vec<_>, _>>()?;
    let result = target.mutate(operation(paths)).await?;
    let paths = extract(result).ok_or_else(|| crate::reply::result_mismatch(command))?;
    let text = render(&paths);
    Output::new(command, &StageOutcome { paths }, text)
}

pub async fn restore(paths: Vec<String>, yes: bool, target: &Target) -> Result<Output, Failure> {
    if !yes {
        return Err(Error::Validation { reason: RESTORE_CONFIRM_REQUIRED.to_owned() }.into());
    }
    let paths =
        paths.iter().map(|path| target.path_argument(path)).collect::<Result<Vec<_>, _>>()?;
    let result = target.mutate(MutationOperation::RestorePaths { paths }).await?;
    let MutationResult::RestorePaths(paths) = result else {
        return Err(crate::reply::result_mismatch(RESTORE_COMMAND));
    };
    let text = views::path_action(RESTORED, &paths);
    Output::new(RESTORE_COMMAND, &StageOutcome { paths }, text)
}

async fn apply_exact(paths: &[String], target: &Target, unstage: bool) -> Result<Output, Failure> {
    let [requested_path] = paths else {
        return Err(Error::Validation { reason: EXACT_PATH_REQUIRED.to_owned() }.into());
    };
    let path = target.path_argument(requested_path)?;
    let identity = git_engine::literal_path_identity(&path);
    let operation = if unstage {
        MutationOperation::UnstageFile { path: identity }
    } else {
        MutationOperation::StageFile { path: identity }
    };
    let result = target.mutate(operation).await.map_err(|failure| {
        if failure.code() == STAGE_PATHSPEC_UNMATCHED_CODE {
            Error::StagePathspecUnmatched { path: requested_path.to_owned() }.into()
        } else {
            failure
        }
    })?;
    let command = if unstage { UNSTAGE_COMMAND } else { STAGE_COMMAND };
    let valid = if unstage {
        matches!(result, MutationResult::UnstageFile(()))
    } else {
        matches!(result, MutationResult::StageFile(()))
    };
    if !valid {
        return Err(crate::reply::result_mismatch(command));
    }
    let paths = vec![path];
    let text = if unstage { views::unstaged(&paths) } else { views::staged(&paths) };
    Output::new(command, &StageOutcome { paths }, text)
}

async fn apply_hunk(id: String, target: &Target, staged: bool) -> Result<Output, Failure> {
    let parsed = parse_hunk_id(&id)?;
    let path = parsed.path.to_owned();
    retry_stale_selection(
        &id,
        || read_hunk_file(&path, target, staged),
        |selection| apply_hunk_selection(selection, target, staged),
    )
    .await?;
    let paths = vec![path];
    let command = if staged { UNSTAGE_COMMAND } else { STAGE_COMMAND };
    let text = if staged { views::unstaged(&paths) } else { views::staged(&paths) };
    Output::new(command, &StageOutcome { paths }, text)
}

async fn read_hunk_file(path: &str, target: &Target, staged: bool) -> Result<DiffFile, Failure> {
    let diff_target = if staged { DiffTarget::IndexToHead } else { DiffTarget::WorkdirToIndex };
    let result =
        target.read(ReadOperation::DiffFile { target: diff_target, path: path.to_owned() }).await?;
    let command = if staged { UNSTAGE_COMMAND } else { STAGE_COMMAND };
    let ReadResult::DiffFile(file) = result else {
        return Err(crate::reply::result_mismatch(command));
    };
    Ok(file)
}

async fn apply_hunk_selection(
    selection: HunkSelection,
    target: &Target,
    staged: bool,
) -> Result<(), Failure> {
    let operation = if staged {
        MutationOperation::UnstageHunk { selection }
    } else {
        MutationOperation::StageHunk { selection }
    };
    let result = target.mutate(operation).await?;
    validate_hunk_result(&result, staged)
}

pub async fn retry_stale_selection<Read, ReadPending, Apply, ApplyPending>(
    id: &str,
    mut read: Read,
    mut apply: Apply,
) -> Result<(), Failure>
where
    Read: FnMut() -> ReadPending,
    ReadPending: Future<Output = Result<DiffFile, Failure>>,
    Apply: FnMut(HunkSelection) -> ApplyPending,
    ApplyPending: Future<Output = Result<(), Failure>>,
{
    parse_hunk_id(id)?;
    let previous = read().await?;
    let selection = match resolve_selection(id, &previous) {
        Ok(selection) => selection,
        Err(Error::HunkIdStale { .. }) => {
            let next = read().await?;
            return apply(resolve_refreshed_selection(id, &next)?).await;
        }
        Err(error) => return Err(error.into()),
    };
    match apply(selection).await {
        Err(failure) if failure.code() == STALE_SELECTION_CODE => {
            let next = read().await?;
            let selection = resolve_refreshed_selection(id, &next)?;
            apply(selection).await
        }
        outcome => outcome,
    }
}

pub fn validate_hunk_result(result: &MutationResult, staged: bool) -> Result<(), Failure> {
    let expected = if staged {
        matches!(result, MutationResult::UnstageHunk(()))
    } else {
        matches!(result, MutationResult::StageHunk(()))
    };
    if expected {
        Ok(())
    } else {
        Err(crate::reply::result_mismatch(if staged { UNSTAGE_COMMAND } else { STAGE_COMMAND }))
    }
}
