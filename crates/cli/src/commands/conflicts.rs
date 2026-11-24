use crate::parse_text;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use clap::{Args, Subcommand};
use serde::Serialize;
use shared_errors::Error;
use shared_types::{
    ConflictBlob, ConflictHunk, ConflictResolution, ConflictResolutionChoice, MergeConflict,
};
use std::borrow::Cow;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LIST_ABOUT: &str = "List unresolved merge conflicts";
const RESOLVE_ABOUT: &str = "Resolve a conflicted path with ours or theirs";
const LIST_COMMAND: &str = "conflicts.list";
const RESOLVE_COMMAND: &str = "conflicts.resolve";
const PATH_HELP: &str = "Conflicted path shown by conflicts list";
const OURS_HELP: &str = "Resolve using our side of the conflict";
const THEIRS_HELP: &str = "Resolve using their side of the conflict";
const CHOICE_REQUIRED: &str = "pass exactly one of --ours or --theirs";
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
    ancestor: Option<CliConflictBlob<'a>>,
    ours: Option<CliConflictBlob<'a>>,
    theirs: Option<CliConflictBlob<'a>>,
    hunks: Vec<CliConflictHunk<'a>>,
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
            ancestor: conflict.ancestor.as_ref().map(CliConflictBlob::from),
            ours: conflict.ours.as_ref().map(CliConflictBlob::from),
            theirs: conflict.theirs.as_ref().map(CliConflictBlob::from),
            hunks: conflict.hunks.iter().map(CliConflictHunk::from).collect(),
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
    #[arg(long, help = OURS_HELP, conflicts_with = "theirs")]
    pub ours: bool,
    #[arg(long, help = THEIRS_HELP)]
    pub theirs: bool,
}

pub async fn run(command: ConflictsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        ConflictsCommand::List => list(target).await,
        ConflictsCommand::Resolve { args } => resolve(target, args).await,
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::MergeConflicts {}).await?;
    let ReadResult::MergeConflicts(conflicts) = &result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    check_conflict_content_size(conflicts)?;
    let paths_result = target.read(ReadOperation::StructuralMergePaths {}).await?;
    let ReadResult::StructuralMergePaths(paths) = paths_result else {
        return Err(result_mismatch(LIST_COMMAND));
    };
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
    let choice = match (args.ours, args.theirs) {
        (true, false) => ConflictResolutionChoice::Ours,
        (false, true) => ConflictResolutionChoice::Theirs,
        _ => return Err(Error::Validation { reason: CHOICE_REQUIRED.to_owned() }.into()),
    };
    let path = target.conflict_path_argument(&args.path)?;
    let resolutions = vec![ConflictResolution { path: path.clone(), choice }];
    let result = target.mutate(MutationOperation::ResolveConflicts { resolutions }).await?;
    let MutationResult::ResolveConflicts(()) = &result else {
        return Err(result_mismatch(RESOLVE_COMMAND));
    };
    let text = views::conflicts_resolve(&path);
    Output::new(RESOLVE_COMMAND, &result, text)
}
