use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::{LocalReviewAuthor, LocalReviewThread};
use store::SqlStore;
use team_docs::{CommentMeta, ReviewThread, ReviewThreadComment, ThreadAnchor, Threads};

use crate::branch_review::{ReviewScope, load_scoped, persist_scoped};
use crate::local_review_quality::{thread, thread_refusal};
use crate::repository_scope::RepositoryAdmission;

const IMPORTED_HUMAN_AUTHOR: &str = "human";
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const REVIEW_REF_TABLE: &str = "local_pull_request";
const REVIEW_MISSING: &str = "local pull request was not found";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalReviewImportReport {
    pub imported: usize,
    pub skipped: usize,
}

fn read_refusal(reason: impl std::fmt::Debug) -> Error {
    Error::LocalReviewRefused { reason: format!("{reason:?}") }
}

fn thread_refused(reason: git_engine::LocalReviewThreadRefusal) -> Error {
    read_refusal(thread_refusal(reason))
}

fn author_name(author: &LocalReviewAuthor) -> String {
    match author {
        LocalReviewAuthor::Human => IMPORTED_HUMAN_AUTHOR.to_owned(),
        LocalReviewAuthor::Agent { name } => name.clone(),
    }
}

fn converted(thread: LocalReviewThread) -> ReviewThread {
    ReviewThread {
        id: thread.id,
        anchors: vec![ThreadAnchor { anchor: thread.anchor, outcome: thread.anchor_outcome }],
        resolved: thread.resolved,
        comments: thread
            .comments
            .into_iter()
            .map(|comment| ReviewThreadComment {
                id: comment.id,
                author: author_name(&comment.author),
                body: comment.body,
                meta: Some(CommentMeta { created_at: comment.created_at, kind: comment.author }),
            })
            .collect(),
    }
}

pub fn import_local_pull_request_threads(
    store: &SqlStore,
    admission: &Arc<RepositoryAdmission>,
    id: &git_engine::LocalPullRequestId,
) -> Result<LocalReviewImportReport> {
    let path = admission
        .canonical()
        .to_str()
        .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
    let record = match git_engine::open_local_pull_request(path, id)? {
        git_engine::OpenLocalPullRequestOutcome::Found(record) => record,
        git_engine::OpenLocalPullRequestOutcome::Missing => {
            return Err(Error::RecordNotFound {
                table: REVIEW_REF_TABLE,
                detail: REVIEW_MISSING.to_owned(),
            });
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(reason) => {
            return Err(read_refusal(reason));
        }
    };
    let manifest = match git_engine::list_local_review_threads(path, id, &record.revision_oid)? {
        git_engine::ListLocalReviewThreadsOutcome::Listed { threads, .. } => threads,
        git_engine::ListLocalReviewThreadsOutcome::Refused(reason) => {
            return Err(thread_refused(reason));
        }
    };
    let scope = ReviewScope::LocalPullRequest {
        root: git_engine::first_parent_root(path, &record.base_oid)?,
        id: id.as_str().to_owned(),
    };
    let document = load_scoped::<Threads>(store, &scope)?;
    let existing = document.threads()?;
    let mut report = LocalReviewImportReport { imported: 0, skipped: 0 };
    for manifest_thread in manifest {
        if existing.iter().any(|present| present.id == manifest_thread.id) {
            report.skipped += 1;
            continue;
        }
        document.import_thread(&converted(thread(manifest_thread)))?;
        report.imported += 1;
    }
    if report.imported > 0 {
        persist_scoped(store, &scope, &document)?;
    }
    Ok(report)
}
