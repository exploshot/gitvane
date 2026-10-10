use crate::commands::revision::resolve_revision;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{CommitNode, DiffFile, DiffTarget, GraphPageRequest, GraphSeedFilter};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "show";
const COMMIT_PREFIX: &str = "commit ";
const BINARY_FILE: &str = "binary file cannot be displayed";

#[derive(Serialize)]
struct ShowResult {
    commit: CommitNode,
    files: Vec<DiffFile>,
}

#[derive(Serialize)]
struct ShowListing {
    operation: &'static str,
    data: ShowResult,
}

pub async fn run(target: &Target, revision: &str) -> Result<Output, Failure> {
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
    let diff_target = match commit.parents.first() {
        Some(parent) => DiffTarget::TreeToTree { old_sha: parent.clone(), new_sha: sha },
        None => DiffTarget::EmptyTreeToTree { new_sha: sha },
    };
    let result = target.read(ReadOperation::Diff { target: diff_target }).await?;
    let ReadResult::Diff(files) = result else {
        return Err(result_mismatch(COMMAND));
    };
    let text = format!(
        "{COMMIT_PREFIX}{}\n{}\n\n{}",
        views::sanitize(&commit.sha),
        views::sanitize(&commit.summary),
        views::diff_patch(&files)
    );
    Output::new(
        COMMAND,
        &ShowListing { operation: COMMAND, data: ShowResult { commit, files } },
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
    let sha = resolve_revision(target, COMMAND, revision).await?;
    let path = target.path_argument(path)?;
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
