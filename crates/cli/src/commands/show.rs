use crate::commands::diff::{all_files, stat_entries};
use crate::commands::revision::resolve_revision;
use crate::reply::{Failure, OperationResult, Output, expect_read};
use crate::target::Target;
use crate::views;
use clap::Args;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{
    CommitNode, DiffFile, DiffFileStats, DiffTarget, GraphPageRequest, GraphSeedFilter,
};
use std::path::{Component, Path};
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "show";
const COMMIT_PREFIX: &str = "commit ";
const BINARY_FILE: &str = "binary file cannot be displayed";
const STAT_REQUIRES_REVISION: &str = "--stat cannot be combined with REV:PATH";
const INVALID_TREE_PATH: &str = "revision path must be relative and contain no '..' or NUL";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ShowArgs {
    #[arg(help = "Revision to show", value_parser = crate::parse_text)]
    pub revision: String,
    #[arg(long, help = "Show commit metadata without the patch", conflicts_with = "stat")]
    pub no_patch: bool,
    #[arg(long, help = "Show per-file change counts instead of the patch")]
    pub stat: bool,
}

#[derive(Serialize)]
pub(crate) struct ShowResult {
    pub(crate) commit: CommitNode,
    pub(crate) files: Vec<DiffFile>,
    pub(crate) stats: Vec<DiffFileStats>,
}

pub async fn run(target: &Target, args: ShowArgs) -> Result<Output, Failure> {
    let ShowArgs { revision, no_patch, stat } = args;
    let revision = revision.as_str();
    if let Some((revision, path)) = revision.split_once(':') {
        if stat {
            return Err(Error::Validation { reason: STAT_REQUIRES_REVISION.to_owned() }.into());
        }
        return file_at_revision(target, revision, path).await;
    }
    let sha = resolve_revision(target, COMMAND, revision).await?;
    let request = GraphPageRequest {
        seed_filter: Some(GraphSeedFilter { hidden_refs: Vec::new(), solo_ref: Some(sha.clone()) }),
        pinned_sha: None,
        cursor: None,
        limit: 1,
    };
    let page = target.read(ReadOperation::GraphPage { request }).await?;
    expect_read!(page, GraphPage(page), COMMAND);
    let commit = page
        .nodes
        .into_iter()
        .next()
        .ok_or_else(|| Error::RevisionNotFound { revision: revision.to_owned() })?;
    if no_patch {
        let text = header(&commit);
        return Output::new(
            COMMAND,
            &OperationResult {
                operation: COMMAND,
                data: ShowResult { commit, files: Vec::new(), stats: Vec::new() },
            },
            text,
        );
    }
    let diff_target = against(commit.parents.first(), sha);
    if stat {
        let stats = stat_entries(target, COMMAND, diff_target, Vec::new(), false).await?;
        let text = format!("{}\n\n{}", header(&commit), views::diff_stats(&stats));
        return Output::new(
            COMMAND,
            &OperationResult {
                operation: COMMAND,
                data: ShowResult { commit, files: Vec::new(), stats },
            },
            text,
        );
    }
    let (files, patch) = commit_patch(target, COMMAND, diff_target).await?;
    let text = format!("{}\n\n{patch}", header(&commit));
    Output::new(
        COMMAND,
        &OperationResult {
            operation: COMMAND,
            data: ShowResult { commit, files, stats: Vec::new() },
        },
        text,
    )
}

pub(crate) fn against(parent: Option<&String>, sha: String) -> DiffTarget {
    match parent {
        Some(parent) => DiffTarget::TreeToTree { old_sha: parent.clone(), new_sha: sha },
        None => DiffTarget::EmptyTreeToTree { new_sha: sha },
    }
}

pub(crate) async fn commit_patch(
    target: &Target,
    command: &'static str,
    diff_target: DiffTarget,
) -> Result<(Vec<DiffFile>, String), Failure> {
    let mut files = all_files(target, command, diff_target).await?;
    let patch = views::diff_patch(&files, false);
    files
        .iter_mut()
        .flat_map(|file| file.hunks.iter_mut())
        .flat_map(|hunk| hunk.lines.iter_mut())
        .for_each(|line| line.raw_content.clear());
    Ok((files, patch))
}

pub(crate) fn header(commit: &CommitNode) -> String {
    format!("{COMMIT_PREFIX}{}\n{}", views::sanitize(&commit.sha), views::sanitize(&commit.summary))
}

#[derive(Serialize)]
struct ShowFileAtRevisionData {
    revision: String,
    path: String,
    content: String,
}

async fn file_at_revision(target: &Target, revision: &str, path: &str) -> Result<Output, Failure> {
    let candidate = Path::new(path);
    if candidate.is_absolute()
        || path.contains('\0')
        || candidate.components().any(|component| matches!(component, Component::ParentDir))
    {
        return Err(Error::Validation { reason: INVALID_TREE_PATH.to_owned() }.into());
    }
    let sha = resolve_revision(target, COMMAND, revision).await?;
    let path = path.to_owned();
    let result = target
        .read(ReadOperation::FileAtRevision { path: path.clone(), revision: sha.clone() })
        .await?;
    expect_read!(result, FileAtRevision(bytes), COMMAND);
    let content = String::from_utf8(bytes)
        .map_err(|_| Error::FileInspectionRefused { path: path.clone(), reason: BINARY_FILE })?;
    Output::new(
        COMMAND,
        &OperationResult {
            operation: COMMAND,
            data: ShowFileAtRevisionData { revision: sha, path, content: content.clone() },
        },
        content,
    )
}
