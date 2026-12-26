use shared_errors::{Error, LocalReviewRefusal, Result};
use shared_types::{
    LocalReviewAnchorOutcome, LocalReviewAuthor, LocalReviewProjectionFailure, LocalReviewThread,
};
use store::SqlStore;
use team_docs::{
    CommentMeta, ReviewThread, ReviewThreadComment, ReviewThreadDocument, ThreadAnchor, Threads,
};

use crate::branch_review::{ReviewScope, load_scoped, persist_scoped};
use crate::local_review_quality::thread;
use crate::local_review_threads::{keep_own_at, preferred_anchor};

const PERSON_AUTHOR: &str = "person";
const REVIEW_REF_TABLE: &str = "local_pull_request";
const MIGRATION_OPERATION: &str = "migrate_local_pull_request_manifest";
const REVIEW_MISSING: &str = "local pull request was not found";

pub(crate) struct ImportedThreads {
    pub record: git_engine::LocalPullRequest,
    pub scope: ReviewScope,
    pub document: ReviewThreadDocument,
    pub legacy_pending: bool,
}

pub(crate) fn author_name(author: &LocalReviewAuthor) -> String {
    match author {
        LocalReviewAuthor::Human | LocalReviewAuthor::Unverified => PERSON_AUTHOR.to_owned(),
        LocalReviewAuthor::Agent { name } => name.clone(),
    }
}

pub(crate) fn comment_meta(created_at: i64, author: &LocalReviewAuthor) -> CommentMeta {
    let kind = match author {
        LocalReviewAuthor::Unverified => LocalReviewAuthor::Human,
        known => known.clone(),
    };
    CommentMeta { created_at, kind }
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
                meta: Some(comment_meta(comment.created_at, &comment.author)),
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
    let reanchored = reanchor(store, path, &record, (&scope, &document))?;
    if imported || reanchored {
        persist_scoped(store, path, &scope, &document)?;
    }
    Ok(ImportedThreads { record, scope, document, legacy_pending: legacy.is_some() })
}

pub(crate) fn migrated_revision_oid(
    path: &str,
    id: &git_engine::LocalPullRequestId,
    record: &git_engine::LocalPullRequest,
) -> Result<String> {
    match git_engine::migrate_local_pull_request_manifest(
        path,
        id,
        &record.revision_oid,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )? {
        git_engine::AdvanceLocalPullRequestHeadOutcome::Advanced(migrated) => {
            Ok(migrated.revision_oid)
        }
        git_engine::AdvanceLocalPullRequestHeadOutcome::Refused(refusal) => {
            Err(Error::Validation {
                reason: format!("local pull request migration refused: {refusal:?}"),
            })
        }
    }
}

pub(crate) fn migration_failure(error: &Error) -> LocalReviewProjectionFailure {
    LocalReviewProjectionFailure {
        operation: MIGRATION_OPERATION.to_owned(),
        table: REVIEW_REF_TABLE.to_owned(),
        detail: error.to_string(),
    }
}

fn reanchor(
    store: &SqlStore,
    path: &str,
    record: &git_engine::LocalPullRequest,
    (scope, document): (&ReviewScope, &ReviewThreadDocument),
) -> Result<bool> {
    let mut changed = false;
    let mut predecessor_heads: Option<Vec<String>> = None;
    for thread in document.threads()? {
        if thread.anchors.iter().any(ThreadAnchor::is_unreadable) {
            continue;
        }
        let current =
            thread.anchors.iter().filter(|placed| placed.anchor.head_oid == record.head_oid);
        let current = preferred_anchor(store, scope, &thread, current)?;
        let held = preferred_anchor(store, scope, &thread, thread.anchors.iter())?;
        let held_own = matches!(held, Some((_, true)));
        if current.is_some_and(|(_, own)| own || !held_own) {
            continue;
        }
        let heads = match &predecessor_heads {
            Some(heads) => heads,
            None => predecessor_heads.insert(predecessor_head_oids(path, record)?),
        };
        let earlier = heads
            .iter()
            .flat_map(|head| thread.anchors.iter().filter(move |it| it.anchor.head_oid == *head));
        let (source, own) = match preferred_anchor(store, scope, &thread, earlier)? {
            Some(found) => found,
            None if current.is_some() => continue,
            None => (thread.anchors.first().ok_or_else(malformed_record)?, false),
        };
        if current.is_some() && !own {
            continue;
        }
        let placed = match source.outcome {
            LocalReviewAnchorOutcome::Orphaned { .. } => {
                orphaned_at_head(record, source, source.outcome.clone())
            }
            _ => match reconciled(path, record, source) {
                Ok(placed) => placed,
                Err(error) if !own => {
                    let reason = error.to_string();
                    let outcome = LocalReviewAnchorOutcome::Orphaned { reason };
                    orphaned_at_head(record, source, outcome)
                }
                Err(error) => return Err(error),
            },
        };
        keep_own_at(store, scope, &thread, (&source.anchor, &placed.anchor))?;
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
            return Err(malformed_record());
        };
        heads.push(predecessor.head_oid.clone());
        current = predecessor;
    }
    Ok(heads)
}

fn reconciled(
    path: &str,
    record: &git_engine::LocalPullRequest,
    source: &ThreadAnchor,
) -> Result<ThreadAnchor> {
    let (mut anchor, outcome) = git_engine::reconcile_local_review_anchor(
        path,
        &record.base_oid,
        &source.anchor.head_oid,
        &record.head_oid,
        source.anchor.clone(),
    )?;
    if matches!(outcome, LocalReviewAnchorOutcome::Orphaned { .. }) {
        anchor.base_oid = record.base_oid.clone();
        anchor.head_oid = record.head_oid.clone();
    }
    Ok(ThreadAnchor { anchor, outcome })
}

fn orphaned_at_head(
    record: &git_engine::LocalPullRequest,
    source: &ThreadAnchor,
    outcome: LocalReviewAnchorOutcome,
) -> ThreadAnchor {
    let mut anchor = source.anchor.clone();
    anchor.base_oid = record.base_oid.clone();
    anchor.head_oid = record.head_oid.clone();
    ThreadAnchor { anchor, outcome }
}

pub(crate) fn malformed_record() -> Error {
    team_docs::rejected(shared_errors::TeamDocumentRejection::MalformedRecord)
}
