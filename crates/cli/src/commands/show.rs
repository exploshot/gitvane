use crate::commands::revision::resolve_revision;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{
    CommitNode, DiffFile, DiffFileStats, DiffTarget, GraphPageRequest, GraphSeedFilter,
};
use std::path::{Component, Path};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "show";
const COMMIT_PREFIX: &str = "commit ";
const BINARY_FILE: &str = "binary file cannot be displayed";
const INVALID_TREE_PATH: &str = "revision path must be relative and contain no '..' or NUL";

#[derive(Serialize)]
struct ShowResult {
    commit: CommitNode,
    files: Vec<DiffFile>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stats: Vec<DiffFileStats>,
}

#[derive(Serialize)]
struct ShowListing {
    operation: &'static str,
    data: ShowResult,
}

pub async fn run(
    target: &Target,
    revision: &str,
    no_patch: bool,
    stat: bool,
) -> Result<Output, Failure> {
    if let Some((revision, path)) = revision.split_once(':') {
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
    let ReadResult::GraphPage(page) = page else {
        return Err(result_mismatch(COMMAND));
    };
    let commit = page
        .nodes
        .into_iter()
        .next()
        .ok_or_else(|| Error::RevisionNotFound { revision: revision.to_owned() })?;
    if no_patch {
        let text = format!(
            "{COMMIT_PREFIX}{}\n{}",
            views::sanitize(&commit.sha),
            views::sanitize(&commit.summary)
        );
        return Output::new(
            COMMAND,
            &ShowListing {
                operation: COMMAND,
                data: ShowResult { commit, files: Vec::new(), stats: Vec::new() },
            },
            text,
        );
    }
    let diff_target = match commit.parents.first() {
        Some(parent) => DiffTarget::TreeToTree { old_sha: parent.clone(), new_sha: sha },
        None => DiffTarget::EmptyTreeToTree { new_sha: sha },
    };
    if stat {
        let result = target
            .read(ReadOperation::DiffStats {
                target: diff_target,
                paths: Vec::new(),
                tracked_only: true,
            })
            .await?;
        let ReadResult::DiffStats(stats) = result else {
            return Err(result_mismatch(COMMAND));
        };
        let text = format!(
            "{COMMIT_PREFIX}{}\n{}\n\n{}",
            views::sanitize(&commit.sha),
            views::sanitize(&commit.summary),
            views::diff_stats(&stats)
        );
        return Output::new(
            COMMAND,
            &ShowListing {
                operation: COMMAND,
                data: ShowResult { commit, files: Vec::new(), stats },
            },
            text,
        );
    }
    let result =
        target.read_diff_with_progress(ReadOperation::Diff { target: diff_target }).await?;
    let ReadResult::Diff(mut files) = result else {
        return Err(result_mismatch(COMMAND));
    };
    let text = format!(
        "{COMMIT_PREFIX}{}\n{}\n\n{}",
        views::sanitize(&commit.sha),
        views::sanitize(&commit.summary),
        views::diff_patch(&files)
    );
    files
        .iter_mut()
        .flat_map(|file| file.hunks.iter_mut())
        .flat_map(|hunk| hunk.lines.iter_mut())
        .for_each(|line| line.raw_content.clear());
    Output::new(
        COMMAND,
        &ShowListing { operation: COMMAND, data: ShowResult { commit, files, stats: Vec::new() } },
        text,
    )
}

#[derive(Serialize)]
struct ShowFileAtRevision {
    operation: &'static str,
    data: ShowFileAtRevisionData,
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
    let ReadResult::FileAtRevision(bytes) = result else {
        return Err(result_mismatch(COMMAND));
    };
    let content = String::from_utf8(bytes)
        .map_err(|_| Error::FileInspectionRefused { path: path.clone(), reason: BINARY_FILE })?;
    Output::new(
        COMMAND,
        &ShowFileAtRevision {
            operation: COMMAND,
            data: ShowFileAtRevisionData { revision: sha, path, content: content.clone() },
        },
        content,
    )
}
