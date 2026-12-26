use crate::commands::diff::{self, DiffRange};
use crate::commands::revision::resolve_revision;
use crate::commands::stage::RESTORE_WITHOUT_BACKUP_HELP;
use crate::parse_text;
use crate::reply::{Failure, Output, expect_mutation, expect_read};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use rustix::fs::{Mode, OFlags, open, openat};
use rustix::io::Errno;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{
    ConflictResolution, DestructiveOperation, DiffContextRequest, DiffTarget, HistoryEdit,
    PatchApplyRequest, RebasePause, RebasePlan, SuggestionApplyRequest, WorkingFileRead,
    WorkingFileSaveRequest,
};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use workspace_runtime::hunk_id::{parse_hunk_id, resolve_hunk, resolve_selection};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
const BRANCHES_ABOVE_CHECK_FAILED: &str =
    "Could not check whether other branches are built on the old commits.";
const RESTACK_COMMAND_HINT: &str = " In a stack: gv stack restack <stack>, after gv stack sync \
    <stack> --adopt-rewritten <branch> (not for the trunk).";
const CONFIRM_REQUIRED: &str = "this operation requires --yes after reviewing its plan or diff";
const REMOTE_CHECK_FAILED: &str =
    "could not check whether this rewrites commits already on a remote; proceeding with --yes";
const INVALID_JSON: &str = "invalid structured request";
const STRUCTURED_TEXT_OPERATION: &str = "cli_structured_text";
const FILE_READ: &str = "git.file.read";
const FILE_SAVE: &str = "git.file.save";
const FILE_APPLY_SUGGESTION: &str = "git.file.apply-suggestion";
const FILE_IGNORE: &str = "git.file.ignore";
const FILE_OPEN: &str = "git.file.open";
const FILE_REVEAL: &str = "git.file.reveal";
const PATCH_APPLY: &str = "git.patch.apply";
const PATCH_FROM_COMMIT: &str = "git.patch.from-commit";
const DIFF_CONTEXT: &str = "git.diff.context";
const DIFF_FILE: &str = "git.diff.file";
const DIFF_WIP: &str = "git.diff.wip";
const DIFF_MERGE_BASE: &str = "git.diff.merge-base";
const HUNK_DISCARD: &str = "git.hunk.discard";
const FILE_REVERT: &str = "git.file.revert";
const FILE_REVERT_ABOUT: &str = "Undo one committed file change in the working tree";
const FILE_REVERT_NO_PATH: &str = "the selected diff file has no path";
const FILE_RANGE_HELP: &str = "Committed OLD..NEW range to revert this file from";
const HUNK_REVERT: &str = "git.hunk.revert";
const HISTORY_APPLY: &str = "git.history-edit.apply";
const LOSS_CHECK_FAILED: &str = "What would be lost could not be checked.";
const HISTORY_PREVIEW: &str = "git.history-edit.preview";
const REBASE_PARSE: &str = "git.rebase.parse";
const REBASE_EXECUTE: &str = "git.rebase.execute";
const REBASE_CONTINUE: &str = "git.rebase.continue-plan";
const CONFLICTS_RESOLVE: &str = "git.conflicts.resolve-plan";
const FILE_ABOUT: &str = "Read, save, ignore, open or reveal working files";
const PATCH_ABOUT: &str = "Apply a patch or create one from a commit";
const DIFF_ABOUT: &str = "Inspect diff context and worktree comparisons";
const HUNK_ABOUT: &str = "Discard a working tree hunk or revert a committed one";
const HISTORY_ABOUT: &str = "Preview or apply a history edit";
const REBASE_ABOUT: &str = "Parse, execute or continue a rebase plan";
const CONFLICTS_ABOUT: &str = "Resolve a plan of merge conflicts";
const FILE_READ_ABOUT: &str = "Read a working file and its version";
const FILE_SAVE_ABOUT: &str = "Save a version checked working file";
const FILE_APPLY_SUGGESTION_ABOUT: &str =
    "Apply a review suggestion to the checked out pull request head";
const FILE_IGNORE_ABOUT: &str = "Add a working file to Git ignore rules";
const FILE_OPEN_ABOUT: &str = "Open a working file with the system default application";
const FILE_REVEAL_ABOUT: &str = "Reveal a working file in the system file manager";
const PATCH_APPLY_ABOUT: &str = "Apply a Git patch to the working tree";
const PATCH_FROM_COMMIT_ABOUT: &str = "Create an email patch from a commit";
const DIFF_CONTEXT_ABOUT: &str = "Read unchanged lines around a diff hunk";
const DIFF_FILE_ABOUT: &str = "Inspect one changed file";
const DIFF_FILE_STAGED_HELP: &str = "Inspect an index change against HEAD";
const DIFF_WIP_ABOUT: &str = "Diff a worktree against a target revision";
const DIFF_MERGE_BASE_ABOUT: &str = "Find the merge base of two commits";
const HUNK_DISCARD_ABOUT: &str = "Discard a digest checked hunk";
const HUNK_REVERT_ABOUT: &str = "Undo one hunk of a committed range in the working tree";
const HUNK_RANGE_HELP: &str = "Range whose gv diff --range --hunks listing holds the id";
const HISTORY_APPLY_ABOUT: &str = "Apply a history edit";
const HISTORY_PREVIEW_ABOUT: &str = "Preview a destructive operation";
const REBASE_PARSE_ABOUT: &str = "Validate and normalize a rebase plan";
const REBASE_EXECUTE_ABOUT: &str = "Execute a rebase plan";
const REBASE_CONTINUE_ABOUT: &str = "Continue a paused rebase plan";
const CONFLICTS_RESOLVE_ABOUT: &str = "Resolve conflict paths from a JSON plan";
const PATH_HELP: &str = "Path relative to the selected repository";
const JSON_HELP: &str = "JSON request matching the GUI operation";
const PATCH_HELP: &str = "Git diff text to apply";
const OID_HELP: &str = "Commit object id";
const REF_HELP: &str = "Target revision";
const HUNK_ID_HELP: &str = "Digest checked id from gv diff --hunks";
const CONFIRM_HELP: &str = "Confirm after reviewing the plan or diff";
const BASE_HELP: &str = "First commit object id";
const HEAD_HELP: &str = "Second commit object id";
const INPUT_FILE_HELP: &str = "Read input from a file, or - for standard input";
const INPUT_OPERATION: &str = "cli_input";
const INPUT_TOO_LARGE: &str = "input exceeds the command limit";
const INPUT_NOT_UTF8: &str = "input is not UTF-8";
const MCP_INPUT_OUTSIDE_GRANT: &str = "MCP input file must be inside the granted repository";
const MCP_INPUT_NOT_REGULAR: &str = "MCP input file must be a regular file";
const JSON_OVERHEAD_BYTES: usize = 1024 * 1024;
const JSON_STRING_ESCAPE_MULTIPLIER: usize = 6;
const JSON_BYTE_ARRAY_MULTIPLIER: usize = 4;
const FILE_SAVE_INPUT_BYTES: usize =
    JSON_STRING_ESCAPE_MULTIPLIER * git_engine::MAX_EDIT_BYTES + JSON_OVERHEAD_BYTES;
const REBASE_PLAN_INPUT_BYTES: usize =
    JSON_STRING_ESCAPE_MULTIPLIER * git_engine::MAX_EDIT_BYTES + JSON_OVERHEAD_BYTES;
const CONFLICT_INPUT_BYTES: usize =
    JSON_BYTE_ARRAY_MULTIPLIER * git_engine::MAX_MERGED_CONFLICT_BATCH_BYTES + JSON_OVERHEAD_BYTES;
const STDIN_PATH: &str = "-";
#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum GitCommand {
    #[command(about = FILE_ABOUT)]
    File {
        #[command(subcommand)]
        command: FileCommand,
    },
    #[command(about = PATCH_ABOUT)]
    Patch {
        #[command(subcommand)]
        command: PatchCommand,
    },
    #[command(about = DIFF_ABOUT)]
    Diff {
        #[command(subcommand)]
        command: DiffCommand,
    },
    #[command(about = HUNK_ABOUT)]
    Hunk {
        #[command(subcommand)]
        command: HunkCommand,
    },
    #[command(about = HISTORY_ABOUT)]
    HistoryEdit {
        #[command(subcommand)]
        command: HistoryEditCommand,
    },
    #[command(about = REBASE_ABOUT)]
    Rebase {
        #[command(subcommand)]
        command: RebasePlanCommand,
    },
    #[command(about = CONFLICTS_ABOUT)]
    Conflicts {
        #[command(subcommand)]
        command: ConflictPlanCommand,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum FileCommand {
    #[command(about = FILE_REVERT_ABOUT)]
    Revert {
        #[arg(help = PATH_HELP, value_parser = parse_text)]
        path: String,
        #[arg(long, value_name = "OLD..NEW", help = FILE_RANGE_HELP, value_parser = diff::parse_range)]
        range: DiffRange,
        #[arg(long, help = CONFIRM_HELP)]
        yes: bool,
    },
    #[command(about = FILE_READ_ABOUT)]
    Read {
        #[arg(help = PATH_HELP, value_parser = parse_text)]
        path: String,
    },
    #[command(about = FILE_SAVE_ABOUT)]
    Save {
        #[arg(help = JSON_HELP, value_parser = parse_text, required_unless_present = "input_file", conflicts_with = "input_file")]
        request: Option<String>,
        #[arg(long, help = INPUT_FILE_HELP, required_unless_present = "request", allow_hyphen_values = true)]
        input_file: Option<PathBuf>,
    },
    #[command(about = FILE_APPLY_SUGGESTION_ABOUT)]
    ApplySuggestion {
        #[arg(help = JSON_HELP, value_parser = parse_text, required_unless_present = "input_file", conflicts_with = "input_file")]
        request: Option<String>,
        #[arg(long, help = INPUT_FILE_HELP, required_unless_present = "request", allow_hyphen_values = true)]
        input_file: Option<PathBuf>,
    },
    #[command(about = FILE_IGNORE_ABOUT)]
    Ignore {
        #[arg(help = PATH_HELP, value_parser = parse_text)]
        path: String,
    },
    #[command(about = FILE_OPEN_ABOUT)]
    Open {
        #[arg(help = PATH_HELP, value_parser = parse_text)]
        path: String,
    },
    #[command(about = FILE_REVEAL_ABOUT)]
    Reveal {
        #[arg(help = PATH_HELP, value_parser = parse_text)]
        path: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PatchCommand {
    #[command(about = PATCH_APPLY_ABOUT)]
    Apply {
        #[arg(help = PATCH_HELP, value_parser = parse_text, required_unless_present = "input_file", conflicts_with = "input_file")]
        patch: Option<String>,
        #[arg(long, help = INPUT_FILE_HELP, required_unless_present = "patch", allow_hyphen_values = true)]
        input_file: Option<PathBuf>,
        #[arg(long, help = CONFIRM_HELP)]
        yes: bool,
    },
    #[command(about = PATCH_FROM_COMMIT_ABOUT)]
    FromCommit {
        #[arg(help = OID_HELP, value_parser = parse_text)]
        commit_oid: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum DiffCommand {
    #[command(about = DIFF_FILE_ABOUT)]
    File {
        #[arg(help = PATH_HELP, value_parser = parse_text)]
        path: String,
        #[arg(long, help = DIFF_FILE_STAGED_HELP)]
        staged: bool,
    },
    #[command(about = DIFF_CONTEXT_ABOUT)]
    Context {
        #[arg(help = JSON_HELP, value_parser = parse_text)]
        request: String,
    },
    #[command(about = DIFF_WIP_ABOUT)]
    Wip {
        #[arg(help = REF_HELP, value_parser = parse_text)]
        target_ref: String,
    },
    #[command(about = DIFF_MERGE_BASE_ABOUT)]
    MergeBase {
        #[arg(help = BASE_HELP, value_parser = parse_text)]
        base_sha: String,
        #[arg(help = HEAD_HELP, value_parser = parse_text)]
        head_sha: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum HunkCommand {
    #[command(about = HUNK_DISCARD_ABOUT)]
    Discard {
        #[arg(help = HUNK_ID_HELP, value_parser = parse_text)]
        id: String,
        #[arg(long, help = CONFIRM_HELP)]
        yes: bool,
        #[arg(long, help = RESTORE_WITHOUT_BACKUP_HELP)]
        confirm_without_backup: bool,
    },
    #[command(about = HUNK_REVERT_ABOUT)]
    Revert {
        #[arg(help = HUNK_ID_HELP, value_parser = parse_text)]
        id: String,
        #[arg(long, value_name = "OLD..NEW", help = HUNK_RANGE_HELP, value_parser = diff::parse_range)]
        range: DiffRange,
        #[arg(long, help = CONFIRM_HELP)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum HistoryEditCommand {
    #[command(about = HISTORY_APPLY_ABOUT)]
    Apply {
        #[arg(help = JSON_HELP, value_parser = parse_text)]
        edit: String,
        #[arg(long, help = CONFIRM_HELP)]
        yes: bool,
    },
    #[command(about = HISTORY_PREVIEW_ABOUT)]
    Preview {
        #[arg(help = JSON_HELP, value_parser = parse_text)]
        operation: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RebasePlanCommand {
    #[command(about = REBASE_PARSE_ABOUT)]
    Parse {
        #[arg(help = JSON_HELP, value_parser = parse_text, required_unless_present = "input_file", conflicts_with = "input_file")]
        plan: Option<String>,
        #[arg(long, help = INPUT_FILE_HELP, required_unless_present = "plan", allow_hyphen_values = true)]
        input_file: Option<PathBuf>,
    },
    #[command(about = REBASE_EXECUTE_ABOUT)]
    Execute {
        #[arg(help = JSON_HELP, value_parser = parse_text, required_unless_present = "input_file", conflicts_with = "input_file")]
        plan: Option<String>,
        #[arg(long, help = INPUT_FILE_HELP, required_unless_present = "plan", allow_hyphen_values = true)]
        input_file: Option<PathBuf>,
        #[arg(long, help = CONFIRM_HELP)]
        yes: bool,
    },
    #[command(about = REBASE_CONTINUE_ABOUT)]
    ContinuePlan {
        #[arg(help = JSON_HELP, value_parser = parse_text)]
        pause: String,
        #[arg(long, help = CONFIRM_HELP)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ConflictPlanCommand {
    #[command(about = CONFLICTS_RESOLVE_ABOUT)]
    ResolvePlan {
        #[arg(help = JSON_HELP, value_parser = parse_text, required_unless_present = "input_file", conflicts_with = "input_file")]
        resolutions: Option<String>,
        #[arg(long, help = INPUT_FILE_HELP, required_unless_present = "resolutions", allow_hyphen_values = true)]
        input_file: Option<PathBuf>,
        #[arg(long, help = CONFIRM_HELP)]
        yes: bool,
    },
}

fn json_request<T: DeserializeOwned>(value: &str) -> Result<T, Failure> {
    serde_json::from_str(value)
        .map_err(|error| Error::Validation { reason: format!("{INVALID_JSON}: {error}") }.into())
}

fn read_input(
    value: Option<String>,
    file: Option<PathBuf>,
    limit: usize,
    target: &Target,
    mcp_input_scope: bool,
) -> Result<String, Failure> {
    let text = match (value, file) {
        (Some(value), None) => value,
        (None, Some(path)) if path.to_str() == Some(STDIN_PATH) => {
            if mcp_input_scope {
                return Err(Error::Validation {
                    reason: crate::mcp::MCP_STDIN_UNAVAILABLE.to_owned(),
                }
                .into());
            }
            read_bounded(std::io::stdin().lock(), limit)?
        }
        (None, Some(path)) => {
            let source = if mcp_input_scope {
                open_mcp_input(&path, target)?
            } else {
                std::fs::File::open(&path).map_err(|error| Error::Repo {
                    operation: INPUT_OPERATION,
                    path: Some(path.clone()),
                    detail: error.to_string(),
                })?
            };
            read_bounded(source, limit)?
        }
        _ => return Err(Error::Validation { reason: INVALID_JSON.to_owned() }.into()),
    };
    if text.len() > limit {
        return Err(Error::Validation { reason: INPUT_TOO_LARGE.to_owned() }.into());
    }
    Ok(text)
}

fn open_mcp_input(path: &Path, target: &Target) -> Result<std::fs::File, Failure> {
    let local = target.local()?;
    let root = local.path();
    let absolute = if path.is_absolute() { path.to_path_buf() } else { root.join(path) };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
        }
    }
    let relative = normalized
        .strip_prefix(root)
        .map_err(|_| Error::Validation { reason: MCP_INPUT_OUTSIDE_GRANT.to_owned() })?;
    if !relative.components().all(|component| matches!(component, Component::Normal(_))) {
        return Err(Error::Validation { reason: MCP_INPUT_OUTSIDE_GRANT.to_owned() }.into());
    }
    let file_name = relative
        .file_name()
        .ok_or_else(|| Error::Validation { reason: MCP_INPUT_NOT_REGULAR.to_owned() })?;
    let admission = local.admission()?;
    let directory_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let directory = open(root, directory_flags, Mode::empty())
        .map_err(|error| mcp_input_open_error(error, root.to_path_buf()))?;
    let mut directory = std::fs::File::from(directory);
    if !admission.matches_directory(&directory)? {
        return Err(Error::Validation { reason: MCP_INPUT_OUTSIDE_GRANT.to_owned() }.into());
    }
    let mut opened_path = root.to_path_buf();
    for component in relative.parent().into_iter().flat_map(Path::components) {
        let Component::Normal(name) = component else {
            return Err(Error::Validation { reason: MCP_INPUT_OUTSIDE_GRANT.to_owned() }.into());
        };
        opened_path.push(name);
        directory = std::fs::File::from(
            openat(&directory, name, directory_flags, Mode::empty())
                .map_err(|error| mcp_input_open_error(error, opened_path.clone()))?,
        );
    }
    opened_path.push(file_name);
    let source = std::fs::File::from(
        openat(
            &directory,
            file_name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| mcp_input_open_error(error, opened_path.clone()))?,
    );
    if !source
        .metadata()
        .map_err(|error| Error::Repo {
            operation: INPUT_OPERATION,
            path: Some(opened_path),
            detail: error.to_string(),
        })?
        .is_file()
    {
        return Err(Error::Validation { reason: MCP_INPUT_NOT_REGULAR.to_owned() }.into());
    }
    Ok(source)
}

fn mcp_input_open_error(error: Errno, path: PathBuf) -> Failure {
    match error {
        Errno::LOOP | Errno::NOTDIR => {
            Error::Validation { reason: MCP_INPUT_OUTSIDE_GRANT.to_owned() }.into()
        }
        _ => {
            Error::Repo { operation: INPUT_OPERATION, path: Some(path), detail: error.to_string() }
                .into()
        }
    }
}

pub(crate) fn read_bounded(source: impl Read, limit: usize) -> Result<String, Failure> {
    let mut bytes = Vec::new();
    source.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|error| Error::Repo {
        operation: INPUT_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    if bytes.len() > limit {
        return Err(Error::Validation { reason: INPUT_TOO_LARGE.to_owned() }.into());
    }
    String::from_utf8(bytes)
        .map_err(|_| Error::Validation { reason: INPUT_NOT_UTF8.to_owned() }.into())
}

pub(crate) fn read_text_file(
    path: &std::path::Path,
    limit: usize,
    unreadable: &str,
) -> Result<String, Failure> {
    let file = std::fs::File::open(path)
        .map_err(|_| Error::Validation { reason: unreadable.to_owned() })?;
    read_bounded(file, limit)
}

pub(super) fn confirmed(yes: bool) -> Result<(), Failure> {
    if yes { Ok(()) } else { Err(Error::Validation { reason: CONFIRM_REQUIRED.to_owned() }.into()) }
}

fn branches_above_note(
    preview: &shared_types::OperationConsequence,
    moved_ref: Option<&str>,
) -> Option<String> {
    let moved = moved_ref.and_then(|reference| reference.strip_prefix(LOCAL_BRANCH_PREFIX));
    let mut above = preview.branches_above.clone();
    above.retain(|name| Some(name.as_str()) != moved);
    shared_types::branches_above_sentence(&above)
        .map(|sentence| format!("{sentence}{RESTACK_COMMAND_HINT}"))
}

fn remote_warning(preview: &shared_types::OperationConsequence) -> Result<Option<String>, Error> {
    let Some(warning) = preview.remote_rewrite.as_ref() else {
        return Ok(None);
    };
    let now =
        providers::contract::time::Clock::unix_seconds(&providers::contract::time::SystemClock)?;
    let fetch_note = gitvane_core::relative_time::fetch_relative(warning.last_fetched_unix, now);
    let text = warning.warning_text(fetch_note.as_deref());
    Ok((!text.is_empty()).then_some(text))
}

pub(crate) async fn loss_text(target: &Target, operation: DestructiveOperation) -> String {
    let preview = match target.read(ReadOperation::DestructivePreview { operation }).await {
        Ok(result) => result.into_preview_destructive_operation(),
        Err(_) => return LOSS_CHECK_FAILED.to_owned(),
    };
    match preview {
        Ok(preview) => views::sanitize(&preview.loss_sentences().join(" ")),
        Err(_) => LOSS_CHECK_FAILED.to_owned(),
    }
}

pub(crate) async fn reset_note(target: &Target, branch: &str, target_oid: &str) -> Option<String> {
    let preview = async {
        let tip = format!("refs/heads/{branch}");
        let operation = DestructiveOperation::RewriteRange {
            upstream_oid: Some(target_oid.to_owned()),
            head_oid: resolve_revision(target, HISTORY_PREVIEW, &tip).await?,
        };
        let result = target.read(ReadOperation::DestructivePreview { operation }).await?;
        Ok::<_, Failure>(result.into_preview_destructive_operation()?)
    };
    match preview.await {
        Ok(mut preview) => {
            preview.branches_above.retain(|name| name != branch);
            shared_types::branches_above_sentence(&preview.branches_above)
                .map(|sentence| views::sanitize(&sentence))
        }
        Err(_) => Some(BRANCHES_ABOVE_CHECK_FAILED.to_owned()),
    }
}

pub(crate) async fn warn_rewrite(
    target: &Target,
    operation: DestructiveOperation,
    yes: bool,
) -> Result<(), Failure> {
    warn_rewrite_of(target, operation, None, false, yes).await
}

pub(crate) async fn warn_rewrite_of(
    target: &Target,
    operation: DestructiveOperation,
    moved_ref: Option<&str>,
    signs: bool,
    yes: bool,
) -> Result<(), Failure> {
    let warning = match target.read(ReadOperation::DestructivePreview { operation }).await {
        Ok(result) => {
            expect_read!(result, DestructivePreview(preview), HISTORY_PREVIEW);
            let above = branches_above_note(&preview, moved_ref);
            let resigned = signs && preview.signatures.signing_configured;
            let lost = preview.signatures.sentence().filter(|_| !resigned);
            for note in lost.into_iter().chain(above) {
                eprintln!("{}", views::sanitize(&note));
            }
            remote_warning(&preview)?
        }
        Err(_) if yes => {
            eprintln!("{}", views::sanitize(REMOTE_CHECK_FAILED));
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let Some(warning) = warning else {
        return Ok(());
    };
    if yes {
        eprintln!("{}", views::sanitize(&warning));
        return Ok(());
    }
    Err(Failure::LocalWithWarning {
        error: Box::new(Error::Validation { reason: CONFIRM_REQUIRED.to_owned() }),
        warning: views::sanitize(&warning),
    })
}

fn structured_text<T: Serialize>(value: &T) -> Result<String, Failure> {
    let text = serde_json::to_string_pretty(value).map_err(|error| Error::Repo {
        operation: STRUCTURED_TEXT_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    Ok(format!("{}\n", crate::output::terminal_safe(&text)))
}

pub async fn run(
    command: GitCommand,
    target: &Target,
    mcp_input_scope: bool,
) -> Result<Output, Failure> {
    match command {
        GitCommand::File { command } => file(command, target, mcp_input_scope).await,
        GitCommand::Patch { command } => patch(command, target, mcp_input_scope).await,
        GitCommand::Diff { command } => diff(command, target).await,
        GitCommand::Hunk { command } => hunk(command, target).await,
        GitCommand::HistoryEdit { command } => history_edit(command, target).await,
        GitCommand::Rebase { command } => rebase(command, target, mcp_input_scope).await,
        GitCommand::Conflicts { command } => conflicts(command, target, mcp_input_scope).await,
    }
}

async fn file(
    command: FileCommand,
    target: &Target,
    mcp_input_scope: bool,
) -> Result<Output, Failure> {
    match command {
        FileCommand::Revert { path, range, yes } => {
            confirmed(yes)?;
            let path = target.path_argument(&path)?;
            let diff_target = diff::target_selector(target, false, None, Some(range)).await?;
            let result = target
                .read(ReadOperation::DiffFile { target: diff_target.clone(), path: path.clone() })
                .await?;
            expect_read!(result, DiffFile(file), FILE_REVERT);
            let (path, source_path) = file
                .path_and_source()
                .ok_or_else(|| Error::Validation { reason: FILE_REVERT_NO_PATH.to_owned() })?;
            let result = target
                .mutate(MutationOperation::RevertFile {
                    target: diff_target,
                    path: path.to_owned(),
                    source_path: source_path.to_owned(),
                })
                .await?;
            expect_mutation!(result, RevertFile(discard), FILE_REVERT);
            let mut text = format!("Reverted file {}\n", views::sanitize(path));
            text.push_str(&views::discard_note(&discard));
            Output::new(FILE_REVERT, &discard, text)
        }
        FileCommand::Read { path } => {
            let path = target.path_argument(&path)?;
            let result = target.read(ReadOperation::WorkingFile { path }).await?;
            expect_read!(result, WorkingFile(file), FILE_READ);
            let text = match &file {
                WorkingFileRead::Editable { path, content, .. } => {
                    format!("{}\n{}", views::sanitize(path), crate::output::terminal_safe(content))
                }
                WorkingFileRead::Unavailable { .. } => structured_text(&file)?,
            };
            Output::new(FILE_READ, &file, text)
        }
        FileCommand::Save { request, input_file } => {
            let request =
                read_input(request, input_file, FILE_SAVE_INPUT_BYTES, target, mcp_input_scope)?;
            let mut request: WorkingFileSaveRequest = json_request(&request)?;
            request.path = target.repository_path_argument(&request.path)?;
            let result = target.mutate(MutationOperation::SaveWorkingFile { request }).await?;
            expect_mutation!(result, SaveWorkingFile(saved), FILE_SAVE);
            let text = format!("Saved {}\n", views::sanitize(&saved.path));
            Output::new(FILE_SAVE, &saved, text)
        }
        FileCommand::ApplySuggestion { request, input_file } => {
            let request =
                read_input(request, input_file, FILE_SAVE_INPUT_BYTES, target, mcp_input_scope)?;
            let mut request: SuggestionApplyRequest = json_request(&request)?;
            request.path = target.repository_path_argument(&request.path)?;
            let result = target.mutate(MutationOperation::ApplySuggestion { request }).await?;
            expect_mutation!(result, ApplySuggestion(saved), FILE_APPLY_SUGGESTION);
            let text = format!("Applied suggestion to {}\n", views::sanitize(&saved.path));
            Output::new(FILE_APPLY_SUGGESTION, &saved, text)
        }
        FileCommand::Ignore { path } => {
            let path = target.path_argument(&path)?;
            let result =
                target.mutate(MutationOperation::IgnoreFile { file: path.clone() }).await?;
            expect_mutation!(result, IgnoreFile(()), FILE_IGNORE);
            Output::new(FILE_IGNORE, &(), format!("Ignored {}\n", views::sanitize(&path)))
        }
        FileCommand::Open { path } => {
            let local = target.local()?;
            let path = local.existing_file_path_argument(&path)?;
            local.with_bound_workdir(|directory, repository| {
                workspace_runtime::workdir_files::open_bound_workdir_file(
                    directory,
                    repository,
                    &path,
                    workspace_runtime::workdir_files::open_in_system,
                )
            })?;
            Output::new(FILE_OPEN, &(), format!("Opened {}\n", views::sanitize(&path)))
        }
        FileCommand::Reveal { path } => {
            let local = target.local()?;
            let path = local.existing_file_path_argument(&path)?;
            local.with_bound_workdir(|directory, repository| {
                workspace_runtime::workdir_files::reveal_bound_workdir_file(
                    directory,
                    repository,
                    &path,
                    workspace_runtime::workdir_files::reveal_in_system,
                )
            })?;
            Output::new(FILE_REVEAL, &(), format!("Revealed {}\n", views::sanitize(&path)))
        }
    }
}

async fn patch(
    command: PatchCommand,
    target: &Target,
    mcp_input_scope: bool,
) -> Result<Output, Failure> {
    match command {
        PatchCommand::Apply { patch, input_file, yes } => {
            confirmed(yes)?;
            let patch = read_input(
                patch,
                input_file,
                git_engine::MAX_PATCH_BYTES,
                target,
                mcp_input_scope,
            )?;
            let result = target
                .mutate(MutationOperation::ApplyPatch {
                    request: PatchApplyRequest { patch_text: patch },
                })
                .await?;
            expect_mutation!(result, ApplyPatch(outcome), PATCH_APPLY);
            let text = structured_text(&outcome)?;
            Output::new(PATCH_APPLY, &outcome, text)
        }
        PatchCommand::FromCommit { commit_oid } => {
            let result = target.read(ReadOperation::CommitPatch { commit_oid }).await?;
            expect_read!(result, CommitPatch(patch), PATCH_FROM_COMMIT);
            Output::new(PATCH_FROM_COMMIT, &patch, crate::output::terminal_safe(&patch))
        }
    }
}

async fn diff(command: DiffCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        DiffCommand::File { path, staged } => {
            let path = if git_engine::is_raw_path_identity(&path)? {
                path
            } else {
                target.path_argument(&path)?
            };
            let diff_target =
                if staged { DiffTarget::IndexToHead } else { DiffTarget::WorkdirToIndex };
            let result = target.read(ReadOperation::DiffFile { target: diff_target, path }).await?;
            expect_read!(result, DiffFile(file), DIFF_FILE);
            let text = views::diff_patch(std::slice::from_ref(&file), true);
            Output::new(DIFF_FILE, &file, text)
        }
        DiffCommand::Context { request } => {
            let request: DiffContextRequest = json_request(&request)?;
            let result = target.read(ReadOperation::DiffContext { request }).await?;
            expect_read!(result, DiffContext(lines), DIFF_CONTEXT);
            let text = structured_text(&lines)?;
            Output::new(DIFF_CONTEXT, &lines, text)
        }
        DiffCommand::Wip { target_ref } => {
            let result = target.read(ReadOperation::WorktreeWipDiff { target_ref }).await?;
            expect_read!(result, Diff(files), DIFF_WIP);
            let text = views::diff_patch(&files, true);
            Output::new(DIFF_WIP, &files, text)
        }
        DiffCommand::MergeBase { base_sha, head_sha } => {
            let result =
                target.read(ReadOperation::ResolveMergeBase { base_sha, head_sha }).await?;
            expect_read!(result, ResolveMergeBase(oid), DIFF_MERGE_BASE);
            Output::new(DIFF_MERGE_BASE, &oid, format!("{}\n", views::sanitize(&oid)))
        }
    }
}

async fn hunk(command: HunkCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        HunkCommand::Discard { id, yes, confirm_without_backup } => {
            confirmed(yes)?;
            discard_hunk(&id, confirm_without_backup, target).await
        }
        HunkCommand::Revert { id, range, yes } => {
            confirmed(yes)?;
            revert_hunk(&id, range, target).await
        }
    }
}

async fn revert_hunk(id: &str, range: DiffRange, target: &Target) -> Result<Output, Failure> {
    let path = parse_hunk_id(id)?.path.to_owned();
    let diff_target = diff::target_selector(target, false, None, Some(range)).await?;
    let operation = ReadOperation::DiffFile { target: diff_target.clone(), path: path.clone() };
    let result = target.read(operation).await?;
    expect_read!(result, DiffFile(file), HUNK_REVERT);
    let hunk = resolve_hunk(id, &file)?;
    let operation = MutationOperation::RevertHunk {
        target: diff_target,
        path: path.clone(),
        old_start: hunk.old_start,
        old_lines: hunk.old_lines,
        new_start: hunk.new_start,
        new_lines: hunk.new_lines,
    };
    let result = target.mutate(operation).await?;
    expect_mutation!(result, ApplyPatch(outcome), HUNK_REVERT);
    Output::new(HUNK_REVERT, &outcome, format!("Reverted hunk in {}\n", views::sanitize(&path)))
}

async fn discard_hunk(
    id: &str,
    confirm_without_backup: bool,
    target: &Target,
) -> Result<Output, Failure> {
    let path = parse_hunk_id(id)?.path.to_owned();
    let result = target
        .read(ReadOperation::DiffFile { target: DiffTarget::WorkdirToIndex, path: path.clone() })
        .await?;
    expect_read!(result, DiffFile(file), HUNK_DISCARD);
    let selection = resolve_selection(id, &file)?;
    let result =
        target.mutate(MutationOperation::DiscardHunk { selection, confirm_without_backup }).await?;
    expect_mutation!(result, DiscardHunk(discard), HUNK_DISCARD);
    let mut text = format!("Discarded hunk in {}\n", views::sanitize(&path));
    text.push_str(&views::discard_note(&discard));
    Output::new(HUNK_DISCARD, &discard, text)
}

async fn history_edit(command: HistoryEditCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        HistoryEditCommand::Apply { edit, yes } => {
            let edit: HistoryEdit = json_request(&edit)?;
            warn_rewrite(target, DestructiveOperation::HistoryEdit { edit: edit.clone() }, yes)
                .await?;
            confirmed(yes)?;
            let result = target.mutate(MutationOperation::HistoryEdit { edit }).await?;
            expect_mutation!(result, HistoryEdit(execution), HISTORY_APPLY);
            let text = views::rebase_execution(&execution);
            Output::new(HISTORY_APPLY, &execution, text)
        }
        HistoryEditCommand::Preview { operation } => {
            let operation: DestructiveOperation = json_request(&operation)?;
            let result = target.read(ReadOperation::DestructivePreview { operation }).await?;
            expect_read!(result, DestructivePreview(preview), HISTORY_PREVIEW);
            let mut text = structured_text(&preview)?;
            if let Some(note) = branches_above_note(&preview, None) {
                text.push_str(&views::sanitize(&note));
                text.push('\n');
            }
            if let Some(warning) = remote_warning(&preview)? {
                text.push_str(&views::sanitize(&warning));
                text.push('\n');
            }
            Output::new(HISTORY_PREVIEW, &preview, text)
        }
    }
}

async fn rebase(
    command: RebasePlanCommand,
    target: &Target,
    mcp_input_scope: bool,
) -> Result<Output, Failure> {
    match command {
        RebasePlanCommand::Parse { plan, input_file } => {
            let plan =
                read_input(plan, input_file, REBASE_PLAN_INPUT_BYTES, target, mcp_input_scope)?;
            let digest = format!("{:x}", Sha256::digest(plan.as_bytes()));
            let plan: RebasePlan = json_request(&plan)?;
            let result = target.read(ReadOperation::ParseRebase { plan }).await?;
            expect_read!(result, ParseRebase(plan), REBASE_PARSE);
            let text = views::rebase_plan(&plan);
            Ok(Output::new(REBASE_PARSE, &plan, text)?.with_content_digest(digest))
        }
        RebasePlanCommand::Execute { plan, input_file, yes } => {
            let plan =
                read_input(plan, input_file, REBASE_PLAN_INPUT_BYTES, target, mcp_input_scope)?;
            let plan: RebasePlan = json_request(&plan)?;
            let operation = DestructiveOperation::RewriteRange {
                upstream_oid: Some(plan.upstream_oid.clone()),
                head_oid: plan.head_oid.clone(),
            };
            warn_rewrite(target, operation, yes).await?;
            confirmed(yes)?;
            let result = target.mutate(MutationOperation::ExecuteRebase { plan }).await?;
            expect_mutation!(result, ExecuteRebase(execution), REBASE_EXECUTE);
            let text = views::rebase_execution(&execution);
            Output::new(REBASE_EXECUTE, &execution, text)
        }
        RebasePlanCommand::ContinuePlan { pause, yes } => {
            confirmed(yes)?;
            let pause: RebasePause = json_request(&pause)?;
            let result = target.mutate(MutationOperation::ContinueRebase { pause }).await?;
            expect_mutation!(result, ContinueRebase(execution), REBASE_CONTINUE);
            let text = views::rebase_execution(&execution);
            Output::new(REBASE_CONTINUE, &execution, text)
        }
    }
}

async fn conflicts(
    command: ConflictPlanCommand,
    target: &Target,
    mcp_input_scope: bool,
) -> Result<Output, Failure> {
    let ConflictPlanCommand::ResolvePlan { resolutions, input_file, yes } = command;
    confirmed(yes)?;
    let resolutions =
        read_input(resolutions, input_file, CONFLICT_INPUT_BYTES, target, mcp_input_scope)?;
    let mut resolutions: Vec<ConflictResolution> = json_request(&resolutions)?;
    for resolution in &mut resolutions {
        resolution.path = target.repository_path_argument(&resolution.path)?;
    }
    let paths: Vec<_> = resolutions.iter().map(|resolution| resolution.path.clone()).collect();
    let result = target.mutate(MutationOperation::ResolveConflicts { resolutions }).await?;
    expect_mutation!(result, ResolveConflicts(()), CONFLICTS_RESOLVE);
    Output::new(
        CONFLICTS_RESOLVE,
        &(),
        format!("Resolved {}\n", views::sanitize(&paths.join(", "))),
    )
}
