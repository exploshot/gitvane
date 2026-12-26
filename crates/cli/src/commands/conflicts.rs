use crate::parse_text;
use crate::reply::{Failure, Output, expect_mutation, expect_read};
use crate::target::Target;
use crate::views;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use clap::{Args, Subcommand};
use serde::Serialize;
use shared_errors::Error;
use shared_types::{
    ConflictBlob, ConflictHunk, ConflictResolution, ConflictResolutionChoice, ConflictSidesOnly,
    MergeConflict,
};
use std::borrow::Cow;
use std::path::PathBuf;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

const LIST_ABOUT: &str = "List unresolved merge conflicts";
const RESOLVE_ABOUT: &str = "Resolve a conflicted path with ours or theirs";
const LIST_COMMAND: &str = "conflicts.list";
const RESOLVE_COMMAND: &str = "conflicts.resolve";
const PATH_HELP: &str = "Conflicted path shown by conflicts list";
const OURS_HELP: &str = "Resolve using our side of the conflict";
const THEIRS_HELP: &str = "Resolve using their side of the conflict";
const BOTH_OURS_FIRST_HELP: &str = "Resolve using both sides, our side first";
const BOTH_THEIRS_FIRST_HELP: &str = "Resolve using both sides, their side first";
const CHOICE_REQUIRED: &str =
    "pass exactly one of --ours, --theirs, --both-ours-first or --both-theirs-first";
const NO_CONFLICT_AT_PATH: &str = "no conflict at path";
const CONFLICT_OPERATION: &str = "mergeConflicts";
const CONFLICT_LIST_LIMIT_OPERATION: &str = "cli_conflicts_list";
const BASE64_ENCODING: &str = "base64";
const MAX_CONFLICT_LIST_BYTES: usize = 8 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CliConflictResult<'a> {
    operation: &'static str,
    data: Vec<CliMergeConflict<'a>>,
    structurally_resolved_paths: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CliMergeConflict<'a> {
    path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    workdir_oid: Option<&'a str>,
    ancestor: Option<CliConflictBlob<'a>>,
    ours: Option<CliConflictBlob<'a>>,
    theirs: Option<CliConflictBlob<'a>>,
    hunks: Vec<CliConflictHunk<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sides_only: Option<&'a ConflictSidesOnly>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CliConflictBlob<'a> {
    oid: &'a str,
    mode: u32,
    content: Cow<'a, str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    encoding: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CliConflictHunk<'a> {
    ancestor: Option<Cow<'a, str>>,
    ours: Cow<'a, str>,
    theirs: Cow<'a, str>,
    marker_start_line: usize,
    marker_end_line: usize,
    ours_label: &'a str,
    theirs_label: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    ancestor_encoding: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ours_encoding: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    theirs_encoding: Option<&'static str>,
}

fn encoded_content(content: &[u8]) -> (Cow<'_, str>, Option<&'static str>) {
    match std::str::from_utf8(content) {
        Ok(text) => (Cow::Borrowed(text), None),
        Err(_) => (Cow::Owned(STANDARD.encode(content)), Some(BASE64_ENCODING)),
    }
}

fn check_conflict_content_size(conflicts: &[MergeConflict]) -> Result<(), Error> {
    let mut total = 0usize;
    for conflict in conflicts {
        for blob in [&conflict.ancestor, &conflict.ours, &conflict.theirs].into_iter().flatten() {
            total = checked_conflict_content_size(total, blob.content.len())?;
        }
        for hunk in &conflict.hunks {
            for content in
                [hunk.ancestor.as_ref(), Some(&hunk.ours), Some(&hunk.theirs)].into_iter().flatten()
            {
                total = checked_conflict_content_size(total, content.len())?;
            }
            total = checked_conflict_content_size(
                total,
                hunk.ours_label.len() + hunk.theirs_label.len(),
            )?;
        }
    }
    Ok(())
}

fn checked_conflict_content_size(total: usize, next: usize) -> Result<usize, Error> {
    let size = total.checked_add(next).ok_or(Error::OutputLimitExceeded {
        operation: CONFLICT_LIST_LIMIT_OPERATION,
        limit: MAX_CONFLICT_LIST_BYTES,
    })?;
    if size > MAX_CONFLICT_LIST_BYTES {
        return Err(Error::OutputLimitExceeded {
            operation: CONFLICT_LIST_LIMIT_OPERATION,
            limit: MAX_CONFLICT_LIST_BYTES,
        });
    }
    Ok(size)
}

impl<'a> From<&'a ConflictBlob> for CliConflictBlob<'a> {
    fn from(blob: &'a ConflictBlob) -> Self {
        let (content, encoding) = encoded_content(&blob.content);
        Self { oid: &blob.oid, mode: blob.mode, content, encoding }
    }
}

impl<'a> From<&'a ConflictHunk> for CliConflictHunk<'a> {
    fn from(hunk: &'a ConflictHunk) -> Self {
        let (ancestor, ancestor_encoding) = match &hunk.ancestor {
            Some(content) => {
                let (content, encoding) = encoded_content(content);
                (Some(content), encoding)
            }
            None => (None, None),
        };
        let (ours, ours_encoding) = encoded_content(&hunk.ours);
        let (theirs, theirs_encoding) = encoded_content(&hunk.theirs);
        Self {
            ancestor,
            ours,
            theirs,
            marker_start_line: hunk.marker_start_line,
            marker_end_line: hunk.marker_end_line,
            ours_label: &hunk.ours_label,
            theirs_label: &hunk.theirs_label,
            ancestor_encoding,
            ours_encoding,
            theirs_encoding,
        }
    }
}

impl<'a> From<&'a MergeConflict> for CliMergeConflict<'a> {
    fn from(conflict: &'a MergeConflict) -> Self {
        Self {
            path: &conflict.path,
            workdir_oid: conflict.workdir_oid.as_deref(),
            ancestor: conflict.ancestor.as_ref().map(CliConflictBlob::from),
            ours: conflict.ours.as_ref().map(CliConflictBlob::from),
            theirs: conflict.theirs.as_ref().map(CliConflictBlob::from),
            hunks: conflict.hunks.iter().map(CliConflictHunk::from).collect(),
            sides_only: conflict.sides_only.as_ref(),
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ConflictsCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = RESOLVE_ABOUT)]
    Resolve {
        #[command(flatten)]
        args: ResolveArgs,
    },
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ResolveArgs {
    #[arg(value_name = "PATH", help = PATH_HELP, value_parser = parse_text)]
    pub path: String,
    #[arg(
        long,
        help = OURS_HELP,
        conflicts_with_all = ["theirs", "both_ours_first", "both_theirs_first"]
    )]
    pub ours: bool,
    #[arg(long, help = THEIRS_HELP, conflicts_with_all = ["both_ours_first", "both_theirs_first"])]
    pub theirs: bool,
    #[arg(long, help = BOTH_OURS_FIRST_HELP, conflicts_with = "both_theirs_first")]
    pub both_ours_first: bool,
    #[arg(long, help = BOTH_THEIRS_FIRST_HELP)]
    pub both_theirs_first: bool,
}

pub async fn run(command: ConflictsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        ConflictsCommand::List => list(target).await,
        ConflictsCommand::Resolve { args } => resolve(target, args).await,
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::MergeConflicts {}).await?;
    expect_read!(&result, MergeConflicts(conflicts), LIST_COMMAND);
    check_conflict_content_size(conflicts)?;
    let paths_result = target.read(ReadOperation::StructuralMergePaths {}).await?;
    expect_read!(paths_result, StructuralMergePaths(paths), LIST_COMMAND);
    let display = target.path_display()?;
    let text = views::conflicts_list(conflicts, &paths, &display)?;
    let rendered = CliConflictResult {
        operation: CONFLICT_OPERATION,
        data: conflicts.iter().map(CliMergeConflict::from).collect(),
        structurally_resolved_paths: paths,
    };
    Output::new(LIST_COMMAND, &rendered, text)
}

async fn resolve(target: &Target, args: ResolveArgs) -> Result<Output, Failure> {
    let path = target.conflict_path_argument(&args.path)?;
    let result = target.read(ReadOperation::MergeConflicts {}).await?;
    expect_read!(&result, MergeConflicts(conflicts), RESOLVE_COMMAND);
    let conflict = conflicts.iter().find(|conflict| conflict.path == path).ok_or_else(|| {
        Error::Conflict { path: PathBuf::from(&path), detail: NO_CONFLICT_AT_PATH.to_owned() }
    })?;
    let choice = match (args.ours, args.theirs, args.both_ours_first, args.both_theirs_first) {
        (true, false, false, false) => ConflictResolutionChoice::Ours,
        (false, true, false, false) => ConflictResolutionChoice::Theirs,
        (false, false, true, false) => both_choice(conflict, true)?,
        (false, false, false, true) => both_choice(conflict, false)?,
        _ => return Err(Error::Validation { reason: CHOICE_REQUIRED.to_owned() }.into()),
    };
    let resolutions = vec![ConflictResolution {
        path: path.clone(),
        workdir_oid: conflict.workdir_oid.clone(),
        choice,
    }];
    let result = target.mutate(MutationOperation::ResolveConflicts { resolutions }).await?;
    expect_mutation!(&result, ResolveConflicts(()), RESOLVE_COMMAND);
    let text = views::conflicts_resolve(&path);
    Output::new(RESOLVE_COMMAND, &result, text)
}

fn both_choice(
    conflict: &MergeConflict,
    ours_first: bool,
) -> Result<ConflictResolutionChoice, Failure> {
    let content = git_engine::compose_conflict_both(conflict, ours_first)?;
    Ok(ConflictResolutionChoice::Merged { content })
}
