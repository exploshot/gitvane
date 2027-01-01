use super::git::loss_text;
use crate::parse_text;
use crate::reply::{Failure, Output, expect_mutation, expect_read};
use crate::target::Target;
use crate::views;
use clap::Args;
use engine_git::{StagePathspecOutcome, StagePathspecWarning};
use shared_errors::Error;
use shared_types::{
    DestructiveOperation, DiffFile, DiffTarget, DiscardCaptureOutcome, HunkSelection,
    RepositoryStatus, WorkingTreeStatus,
};
use std::future::Future;
use workspace_runtime::hunk_id::{parse_hunk_id, resolve_refreshed_selection, resolve_selection};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::ReadOperation;

pub(super) const STAGE_COMMAND: &str = "stage";
pub(super) const UNSTAGE_COMMAND: &str = "unstage";
pub(super) const RESTORE_COMMAND: &str = "restore";
pub(super) const RESTORE_CONFIRM_REQUIRED: &str =
    "restore discards working-tree changes and requires --yes";
const RESTORE_CONFIRM_HELP: &str = "Confirm discarding the working-tree changes";
pub const RESTORE_WITHOUT_BACKUP_HELP: &str = "Proceed even if a backup cannot be saved first";
pub const PATH_HELP: &str = "File path relative to the current directory";
const ALL_HELP: &str = "Stage the whole worktree, like . from the repository root";
const HUNK_HELP: &str = "Digest-checked hunk id from gv diff --hunks";
const UPDATE_HELP: &str = "Stage modifications and deletions of tracked files only";
const FORCE_HELP: &str = "Stage the path even if ignored by .gitignore; without it a path \
    below an ignored directory is refused and nothing is staged, tracked files included, which \
    git add would stage";
const INTENT_TO_ADD_HELP: &str =
    "Record an untracked path in the index without staging its content";
pub const EXACT_HELP: &str = "Treat one path as a literal file name";
const EXACT_PATH_REQUIRED: &str = "--exact requires exactly one path";
pub const PATHSPEC_UNMATCHED_CODE: &str = "stage_pathspec_unmatched";
const STALE_SELECTION_CODE: &str = "stale_hunk_selection";
const EMBEDDED_REPOSITORY_WARNING: &str = "adding embedded git repository";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct StageArgs {
    #[command(flatten)]
    pub args: PathsArgs,
    #[arg(short = 'A', long, help = ALL_HELP, group = "PathsArgs")]
    pub all: bool,
    #[arg(short = 'u', long, help = UPDATE_HELP, group = "PathsArgs")]
    pub update: bool,
    #[arg(long, help = EXACT_HELP, requires = "paths", conflicts_with = "hunk")]
    pub exact: bool,
    #[arg(short = 'f', long, help = FORCE_HELP, conflicts_with_all = ["hunk", "exact", "update"])]
    pub force: bool,
    #[arg(short = 'N', long, help = INTENT_TO_ADD_HELP, requires = "paths", conflicts_with_all = ["hunk", "exact", "force", "update"])]
    pub intent_to_add: bool,
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct RestoreArgs {
    #[arg(value_name = "PATH", required = true, help = PATH_HELP, value_parser = crate::parse_text)]
    pub paths: Vec<String>,
    #[arg(long, help = RESTORE_CONFIRM_HELP)]
    pub yes: bool,
    #[arg(long, help = RESTORE_WITHOUT_BACKUP_HELP)]
    pub confirm_without_backup: bool,
}

#[derive(Debug, Args, PartialEq, Eq)]
#[group(required = true, multiple = false)]
pub struct PathsArgs {
    #[arg(value_name = "PATH", help = PATH_HELP, value_parser = parse_text)]
    pub paths: Vec<String>,
    #[arg(long, value_name = "ID", help = HUNK_HELP, conflicts_with = "paths", value_parser = parse_text)]
    pub hunk: Option<String>,
}

#[derive(Debug, serde::Serialize)]
pub(super) struct StageOutcome {
    pub(super) paths: Vec<String>,
}

#[derive(Debug, serde::Serialize)]
pub(super) struct RestoreOutput {
    pub(super) paths: Vec<String>,
    #[serde(flatten)]
    pub(super) discard: DiscardCaptureOutcome,
}

pub async fn stage(args: StageArgs, target: &Target) -> Result<Output, Failure> {
    let StageArgs { args: PathsArgs { paths, hunk }, all, update, exact, force, intent_to_add } =
        args;
    if update {
        return stage_tracked(target).await;
    }
    if intent_to_add {
        return apply_to_paths(
            STAGE_COMMAND,
            &paths,
            target,
            |paths| MutationOperation::IntentToAddPaths { paths },
            MutationResult::into_intent_to_add_paths,
            views::intent_to_add,
        )
        .await;
    }
    if let Some(id) = hunk {
        return apply_hunk(id, target, false).await;
    }
    if exact {
        return apply_exact(&paths, target, false).await;
    }
    let pathspecs = if all { vec![String::new()] } else { pathspec_arguments(&paths, target)? };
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

async fn stage_tracked(target: &Target) -> Result<Output, Failure> {
    expect_read!(target.read(ReadOperation::Status {}).await?, Status(status), STAGE_COMMAND);
    let paths = tracked_changes(status);
    for path in &paths {
        let staged = target.mutate(MutationOperation::StageFile { path: path.clone() }).await?;
        expect_mutation!(staged, StageFile(()), STAGE_COMMAND);
    }
    let text = views::staged(&paths);
    Output::new(STAGE_COMMAND, &StageOutcome { paths }, text)
}

pub(super) fn tracked_changes(status: RepositoryStatus) -> Vec<String> {
    status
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
        .collect()
}

async fn stage_pathspecs(
    pathspecs: Vec<String>,
    force: bool,
    target: &Target,
) -> Result<StagePathspecOutcome, Failure> {
    let result =
        target.mutate(MutationOperation::StagePathspec { paths: pathspecs, force }).await?;
    expect_mutation!(result, StagePathspec(touched), STAGE_COMMAND);
    Ok(touched)
}

pub(crate) fn pathspec_arguments(
    paths: &[String],
    target: &Target,
) -> Result<Vec<String>, Failure> {
    paths
        .iter()
        .map(|path| {
            engine_git::refuse_unsupported_magic(path)?;
            let (magic, body) = engine_git::split_pathspec_magic(path);
            let Some(rooted) = engine_git::rooted_pathspec_magic(magic) else {
                return Ok(path.clone());
            };
            let resolved = target.path_argument(body)?;
            if magic.is_empty() && !resolved.starts_with(engine_git::PATHSPEC_MAGIC_MARKER) {
                Ok(resolved)
            } else {
                Ok(format!("{rooted}{resolved}"))
            }
        })
        .collect()
}

fn path_arguments(paths: &[String], target: &Target) -> Result<Vec<String>, Failure> {
    paths.iter().map(|path| target.path_argument(path)).collect()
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
        MutationResult::into_unstage_paths,
        views::unstaged,
    )
    .await
}

async fn apply_to_paths(
    command: &'static str,
    paths: &[String],
    target: &Target,
    operation: fn(Vec<String>) -> MutationOperation,
    extract: fn(MutationResult) -> Result<Vec<String>, Error>,
    render: fn(&[String]) -> String,
) -> Result<Output, Failure> {
    let paths = path_arguments(paths, target)?;
    let result = target.mutate(operation(paths)).await?;
    let paths = extract(result)?;
    let text = render(&paths);
    Output::new(command, &StageOutcome { paths }, text)
}

pub async fn restore(args: RestoreArgs, target: &Target) -> Result<Output, Failure> {
    let RestoreArgs { paths, yes, confirm_without_backup } = args;
    let paths = path_arguments(&paths, target)?;
    let operation = DestructiveOperation::DiscardFiles { paths: paths.clone() };
    let loss = loss_text(target, operation).await;
    if !yes {
        return Err(Failure::LocalWithWarning {
            error: Box::new(Error::Validation { reason: RESTORE_CONFIRM_REQUIRED.to_owned() }),
            warning: loss,
        });
    }
    let operation = MutationOperation::RestorePaths {
        paths: paths.clone(),
        confirm_without_backup,
        confirmed_unsaved_paths: Vec::new(),
    };
    let result = target.mutate(operation).await?;
    expect_mutation!(result, RestorePaths(discard), RESTORE_COMMAND);
    let mut text = views::restored(&paths);
    text.push_str(&views::discard_note(&discard));
    let output = Output::new(RESTORE_COMMAND, &RestoreOutput { paths, discard }, text)?;
    Ok(output.with_warning(Some(loss)))
}

async fn apply_exact(paths: &[String], target: &Target, unstage: bool) -> Result<Output, Failure> {
    let [requested_path] = paths else {
        return Err(Error::Validation { reason: EXACT_PATH_REQUIRED.to_owned() }.into());
    };
    let path = target.path_argument(requested_path)?;
    let identity = engine_git::literal_path_identity(&path);
    let operation = if unstage {
        MutationOperation::UnstageFile { path: identity }
    } else {
        MutationOperation::StageFile { path: identity }
    };
    let result = target.mutate(operation).await.map_err(|failure| {
        if failure.code() == PATHSPEC_UNMATCHED_CODE {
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
    expect_read!(result, DiffFile(file), command);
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
