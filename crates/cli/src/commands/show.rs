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
