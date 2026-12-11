use shared_errors::{Error, LocalReviewRefusal, Result};
use shared_types::{LocalReviewAnchorOutcome, LocalReviewAuthor, LocalReviewThread};
use store::SqlStore;
use team_docs::{
    CommentMeta, ReviewThread, ReviewThreadComment, ReviewThreadDocument, ThreadAnchor, Threads,
};

use crate::branch_review::{ReviewScope, load_scoped, persist_scoped};
use crate::local_review_quality::thread;

const IMPORTED_HUMAN_AUTHOR: &str = "human";
const REVIEW_REF_TABLE: &str = "local_pull_request";
const REVIEW_MISSING: &str = "local pull request was not found";
const REVISION_EXHAUSTED: &str = "local pull request revision space is exhausted";

pub(crate) struct ImportedThreads {
    pub record: git_engine::LocalPullRequest,
    pub scope: ReviewScope,
    pub document: ReviewThreadDocument,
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
            return Err(Error::LocalReviewRefused { reason: LocalReviewRefusal::from(&reason) });
        }
    };
    let legacy = match git_engine::list_local_review_threads(path, id, &record.revision_oid)? {
        git_engine::ListLocalReviewThreadsOutcome::Listed { legacy_threads, .. } => legacy_threads,
        git_engine::ListLocalReviewThreadsOutcome::Refused(reason) => {
            return Err(Error::LocalReviewRefused { reason: LocalReviewRefusal::from(&reason) });
        }
    };
    let scope = ReviewScope::LocalPullRequest {
        root: git_engine::first_parent_root(path, &record.base_oid)?,
        id: id.as_str().to_owned(),
    };
    let document = load_scoped::<Threads>(store, &scope)?;
    let existing = document.threads()?;
    let mut imported = false;
    for manifest_thread in legacy.iter().flatten() {
        if existing.iter().any(|present| present.id == manifest_thread.id) {
            continue;
        }
        document.import_thread(&converted(thread(manifest_thread.clone())))?;
        imported = true;
    }
    let reanchored = reanchor(path, &record, &document)?;
    if imported || reanchored {
        persist_scoped(store, &scope, &document)?;
    }
    let record = if legacy.is_some() { migrated(path, id, record)? } else { record };
    Ok(ImportedThreads { record, scope, document })
}

fn migrated(
    path: &str,
    id: &git_engine::LocalPullRequestId,
    record: git_engine::LocalPullRequest,
) -> Result<git_engine::LocalPullRequest> {
    match git_engine::migrate_local_pull_request_manifest(
        path,
        id,
        &record.revision_oid,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )? {
        git_engine::AdvanceLocalPullRequestHeadOutcome::Advanced(migrated) => Ok(migrated),
        git_engine::AdvanceLocalPullRequestHeadOutcome::Refused(reason) => {
            Err(migration_failure(&reason))
        }
    }
}

fn migration_failure(refusal: &git_engine::LocalPullRequestAdvanceRefusal) -> Error {
    use git_engine::LocalPullRequestAdvanceRefusal as Engine;
    let reason = match refusal {
        Engine::Changed { expected_revision_oid, observed_revision_oid: Some(observed) } => {
            LocalReviewRefusal::Changed {
                expected_revision_oid: expected_revision_oid.clone(),
                observed_revision_oid: observed.clone(),
            }
        }
        Engine::Changed { expected_revision_oid, .. } => {
            LocalReviewRefusal::Removed { expected_revision_oid: expected_revision_oid.clone() }
        }
        Engine::Busy => LocalReviewRefusal::Busy,
        Engine::Missing => LocalReviewRefusal::PullRequestMissing,
        Engine::Corrupt(_) => LocalReviewRefusal::Corrupt,
        Engine::RevisionExhausted => {
            return Error::Validation { reason: REVISION_EXHAUSTED.to_owned() };
        }
    };
    Error::LocalReviewRefused { reason }
}

fn reanchor(
    path: &str,
    record: &git_engine::LocalPullRequest,
    document: &ReviewThreadDocument,
) -> Result<bool> {
    let mut changed = false;
    let mut predecessor_heads: Option<Vec<String>> = None;
    for thread in document.threads()? {
        if thread.anchors.iter().any(|placed| placed.anchor.head_oid == record.head_oid) {
            continue;
        }
        let heads = match &predecessor_heads {
            Some(heads) => heads,
            None => predecessor_heads.insert(predecessor_head_oids(path, record)?),
        };
        let source = heads
            .iter()
            .find_map(|head| thread.anchors.iter().find(|placed| placed.anchor.head_oid == *head))
            .ok_or_else(missing_reconciled)?;
        let placed = match source.outcome {
            LocalReviewAnchorOutcome::Orphaned { .. } => orphaned_at_head(record, source),
            _ => reconciled(path, record, &thread.id, source)?,
        };
        document.add_thread_anchor(&thread.id, &placed)?;
        changed = true;
    }
    Ok(changed)
}

fn predecessor_head_oids(path: &str, record: &git_engine::LocalPullRequest) -> Result<Vec<String>> {
    let mut heads = Vec::new();
    let mut current = record.clone();
    while let Some(predecessor_oid) = git_engine::local_pull_request_predecessor_revision_oid(
        path,
        &current.revision_oid,
        current.revision,
    )? {
        let git_engine::OpenLocalPullRequestOutcome::Found(predecessor) =
            git_engine::open_local_pull_request_revision(path, &current.id, &predecessor_oid)?
        else {
            return Err(missing_reconciled());
        };
        heads.push(predecessor.head_oid.clone());
        current = predecessor;
    }
    Ok(heads)
}

fn reconciled(
    path: &str,
    record: &git_engine::LocalPullRequest,
    thread_id: &str,
    source: &ThreadAnchor,
) -> Result<ThreadAnchor> {
    let carried = git_engine::LocalReviewThread {
        id: thread_id.to_owned(),
        anchor: source.anchor.clone(),
        anchor_outcome: git_engine::LocalReviewAnchorOutcome::Kept,
        comments: Vec::new(),
        resolved: false,
    };
    let mut reconciled = git_engine::reconcile_local_review_threads(
        path,
        &record.base_oid,
        &source.anchor.head_oid,
        &record.head_oid,
        vec![carried],
    )?;
    let thread = reconciled.pop().ok_or_else(missing_reconciled)?;
    let outcome = match thread.anchor_outcome {
        git_engine::LocalReviewAnchorOutcome::Kept => LocalReviewAnchorOutcome::Kept,
        git_engine::LocalReviewAnchorOutcome::Moved { previous } => {
            LocalReviewAnchorOutcome::Moved { previous }
        }
        git_engine::LocalReviewAnchorOutcome::Orphaned { reason } => {
            LocalReviewAnchorOutcome::Orphaned { reason }
        }
    };
    let mut anchor = thread.anchor;
    if matches!(outcome, LocalReviewAnchorOutcome::Orphaned { .. }) {
        anchor.base_oid = record.base_oid.clone();
        anchor.head_oid = record.head_oid.clone();
    }
    Ok(ThreadAnchor { anchor, outcome })
}

fn orphaned_at_head(record: &git_engine::LocalPullRequest, source: &ThreadAnchor) -> ThreadAnchor {
    let mut anchor = source.anchor.clone();
    anchor.base_oid = record.base_oid.clone();
    anchor.head_oid = record.head_oid.clone();
    ThreadAnchor { anchor, outcome: source.outcome.clone() }
}

fn missing_reconciled() -> Error {
    Error::TeamDocument { reason: shared_errors::TeamDocumentRejection::MalformedRecord }
}
