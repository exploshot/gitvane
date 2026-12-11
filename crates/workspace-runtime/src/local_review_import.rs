use shared_errors::{Error, Result};
use shared_types::{LocalReviewAuthor, LocalReviewThread};
use store::SqlStore;
use team_docs::{
    CommentMeta, ReviewThread, ReviewThreadComment, ReviewThreadDocument, ThreadAnchor, Threads,
};

use crate::branch_review::{ReviewScope, load_scoped, persist_scoped};
use crate::local_review_quality::{thread, thread_refusal};

const IMPORTED_HUMAN_AUTHOR: &str = "human";
const REVIEW_REF_TABLE: &str = "local_pull_request";
const REVIEW_MISSING: &str = "local pull request was not found";

pub(crate) struct ImportedThreads {
    pub record: git_engine::LocalPullRequest,
    pub scope: ReviewScope,
    pub document: ReviewThreadDocument,
}

pub(crate) fn read_refusal(reason: impl std::fmt::Debug) -> Error {
    Error::LocalReviewRefused { reason: format!("{reason:?}") }
}

fn thread_refused(reason: git_engine::LocalReviewThreadRefusal) -> Error {
    read_refusal(thread_refusal(reason))
}

pub(crate) fn author_name(author: &LocalReviewAuthor) -> String {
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

pub(crate) fn import(
    store: &SqlStore,
    path: &str,
    id: &git_engine::LocalPullRequestId,
) -> Result<ImportedThreads> {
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
    let mut imported = false;
    for manifest_thread in manifest {
        if existing.iter().any(|present| present.id == manifest_thread.id) {
            continue;
        }
        document.import_thread(&converted(thread(manifest_thread)))?;
        imported = true;
    }
    if imported {
        persist_scoped(store, &scope, &document)?;
    }
    Ok(ImportedThreads { record, scope, document })
}
