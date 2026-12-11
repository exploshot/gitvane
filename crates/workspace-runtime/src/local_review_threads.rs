use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::{
    CreateLocalReviewThreadRequest, ListLocalReviewThreadsRequest, LocalPullRequestProjection,
    LocalPullRequestRevisionOid, LocalReviewAnchorOutcome, LocalReviewAuthor, LocalReviewComment,
    LocalReviewThread, LocalReviewThreadListOutcome, LocalReviewThreadListing,
    LocalReviewThreadMutation, LocalReviewThreadMutationOutcome, LocalReviewThreadRefusal,
    ReplyLocalReviewThreadRequest, ResolveLocalReviewThreadRequest,
};
use store::SqlStore;
use team_docs::{
    CommentMeta, MAX_COMMENT_BODY_BYTES, MAX_COMMENTS_PER_THREAD, MAX_REVIEW_THREADS, ReviewThread,
    ReviewThreadDocument, ThreadAnchor,
};

use crate::branch_review::{ReviewScope, persist_scoped};
use crate::local_review_import::{author_name, import, migrated_revision_oid};
use crate::local_review_quality::projection_failure;

const NO_CURRENT_ANCHOR: &str = "no anchor for the current head";

fn malformed() -> Error {
    Error::TeamDocument { reason: TeamDocumentRejection::MalformedRecord }
}

fn document_refusal(reason: &TeamDocumentRejection) -> Option<LocalReviewThreadRefusal> {
    match reason {
        TeamDocumentRejection::DuplicateThread => Some(LocalReviewThreadRefusal::DuplicateThread),
        TeamDocumentRejection::DuplicateComment => Some(LocalReviewThreadRefusal::DuplicateComment),
        TeamDocumentRejection::ThreadLimit => {
            Some(LocalReviewThreadRefusal::ThreadLimit { max: MAX_REVIEW_THREADS as u64 })
        }
        TeamDocumentRejection::CommentLimit => {
            Some(LocalReviewThreadRefusal::CommentLimit { max: MAX_COMMENTS_PER_THREAD as u64 })
        }
        TeamDocumentRejection::BodyTooLarge => Some(LocalReviewThreadRefusal::BodyTooLarge {
            max_bytes: MAX_COMMENT_BODY_BYTES as u64,
        }),
        TeamDocumentRejection::MissingParent => Some(LocalReviewThreadRefusal::ThreadMissing),
        _ => None,
    }
}

fn refused(reason: LocalReviewThreadRefusal) -> LocalReviewThreadMutationOutcome {
    LocalReviewThreadMutationOutcome::Refused { reason }
}

pub(crate) fn shared_thread(thread: ReviewThread, head: &str) -> Result<LocalReviewThread> {
    let (anchor, anchor_outcome) =
        match thread.anchors.iter().find(|candidate| candidate.anchor.head_oid == head) {
            Some(placed) => (placed.anchor.clone(), placed.outcome.clone()),
            None => {
                let stale = thread.anchors.first().ok_or_else(malformed)?;
                (
                    stale.anchor.clone(),
                    LocalReviewAnchorOutcome::Orphaned { reason: NO_CURRENT_ANCHOR.to_owned() },
                )
            }
        };
    let comments = thread
        .comments
        .into_iter()
        .map(|comment| {
            let meta = comment.meta.ok_or_else(malformed)?;
            Ok(LocalReviewComment {
                id: comment.id,
                author: meta.kind,
                body: comment.body,
                created_at: meta.created_at,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(LocalReviewThread {
        id: thread.id,
        anchor,
        anchor_outcome,
        comments,
        resolved: thread.resolved,
    })
}

fn engine_thread(thread: LocalReviewThread) -> git_engine::LocalReviewThread {
    let anchor_outcome = match thread.anchor_outcome {
        LocalReviewAnchorOutcome::Kept => git_engine::LocalReviewAnchorOutcome::Kept,
        LocalReviewAnchorOutcome::Moved { previous } => {
            git_engine::LocalReviewAnchorOutcome::Moved { previous }
        }
        LocalReviewAnchorOutcome::Orphaned { reason } => {
            git_engine::LocalReviewAnchorOutcome::Orphaned { reason }
        }
    };
    git_engine::LocalReviewThread {
        id: thread.id,
        anchor: thread.anchor,
        anchor_outcome,
        comments: thread
            .comments
            .into_iter()
            .map(|comment| git_engine::LocalReviewComment {
                id: comment.id,
                author: match comment.author {
                    LocalReviewAuthor::Human => git_engine::LocalReviewAuthor::Human,
                    LocalReviewAuthor::Agent { name } => {
                        git_engine::LocalReviewAuthor::Agent { name }
                    }
                },
                body: comment.body,
                created_at: comment.created_at,
            })
            .collect(),
        resolved: thread.resolved,
    }
}

pub struct ReviewThreads<'a> {
    store: &'a SqlStore,
    path: &'a str,
    record: git_engine::LocalPullRequest,
    scope: ReviewScope,
    document: ReviewThreadDocument,
    legacy_pending: bool,
}

impl<'a> ReviewThreads<'a> {
    pub fn open(
        store: &'a SqlStore,
        path: &'a str,
        id: &git_engine::LocalPullRequestId,
    ) -> Result<Self> {
        let imported = import(store, path, id)?;
        Ok(Self {
            store,
            path,
            record: imported.record,
            scope: imported.scope,
            document: imported.document,
            legacy_pending: imported.legacy_pending,
        })
    }

    pub fn record(&self) -> &git_engine::LocalPullRequest {
        &self.record
    }

    pub fn unresolved(&self) -> Result<usize> {
        Ok(self.document.threads()?.iter().filter(|thread| !thread.resolved).count())
    }

    pub fn threads(&self) -> Result<Vec<LocalReviewThread>> {
        self.document
            .threads()?
            .into_iter()
            .map(|thread| shared_thread(thread, &self.record.head_oid))
            .collect()
    }

    pub fn engine_threads(&self) -> Result<Vec<git_engine::LocalReviewThread>> {
        Ok(self.threads()?.into_iter().map(engine_thread).collect())
    }

    pub fn listing(
        &self,
        request: &ListLocalReviewThreadsRequest,
    ) -> Result<LocalReviewThreadListOutcome> {
        if let Some(reason) = self.closed(&request.expected_revision_oid, false) {
            return Ok(LocalReviewThreadListOutcome::Refused { reason });
        }
        Ok(LocalReviewThreadListOutcome::Listed {
            result: LocalReviewThreadListing {
                revision_oid: self.revision(),
                threads: self.threads()?,
            },
        })
    }

    pub fn create(
        &self,
        request: &CreateLocalReviewThreadRequest,
    ) -> Result<LocalReviewThreadMutationOutcome> {
        if let Some(reason) = self.closed(&request.expected_revision_oid, true) {
            return Ok(refused(reason));
        }
        let Some(anchor) = git_engine::local_review_anchor(
            self.path,
            &self.record.base_oid,
            &self.record.head_oid,
            &request.file_path,
            request.side,
            request.line,
        )?
        else {
            return Ok(refused(LocalReviewThreadRefusal::AnchorOutsideDiff));
        };
        if request.body.len() > MAX_COMMENT_BODY_BYTES {
            return Ok(refused(LocalReviewThreadRefusal::BodyTooLarge {
                max_bytes: MAX_COMMENT_BODY_BYTES as u64,
            }));
        }
        self.apply(&request.thread_id, |document| {
            document.open_thread(&request.thread_id, &ThreadAnchor::kept(anchor))?;
            document.add_comment(
                &request.thread_id,
                &request.comment_id,
                &author_name(&request.author),
                &request.body,
                &CommentMeta { created_at: request.created_at, kind: request.author.clone() },
            )
        })
    }

    pub fn reply(
        &self,
        request: &ReplyLocalReviewThreadRequest,
    ) -> Result<LocalReviewThreadMutationOutcome> {
        if let Some(reason) = self.closed(&request.expected_revision_oid, true) {
            return Ok(refused(reason));
        }
        self.apply(&request.thread_id, |document| {
            document.add_comment(
                &request.thread_id,
                &request.comment_id,
                &author_name(&request.author),
                &request.body,
                &CommentMeta { created_at: request.created_at, kind: request.author.clone() },
            )
        })
    }

    pub fn resolve(
        &self,
        request: &ResolveLocalReviewThreadRequest,
    ) -> Result<LocalReviewThreadMutationOutcome> {
        if let Some(reason) = self.closed(&request.expected_revision_oid, true) {
            return Ok(refused(reason));
        }
        if !self.document.threads()?.iter().any(|thread| thread.id == request.thread_id) {
            return Ok(refused(LocalReviewThreadRefusal::ThreadMissing));
        }
        self.apply(&request.thread_id, |document| {
            document.set_resolved(&request.thread_id, request.resolved)
        })
    }

    fn revision(&self) -> LocalPullRequestRevisionOid {
        LocalPullRequestRevisionOid::new(self.record.revision_oid.clone())
    }

    fn closed(
        &self,
        expected: &LocalPullRequestRevisionOid,
        writing: bool,
    ) -> Option<LocalReviewThreadRefusal> {
        if expected.as_str() != self.record.revision_oid {
            return Some(LocalReviewThreadRefusal::Changed {
                expected_revision_oid: expected.clone(),
                observed_revision_oid: Some(self.revision()),
            });
        }
        (writing && self.record.state != git_engine::LocalPullRequestState::Open)
            .then_some(LocalReviewThreadRefusal::PullRequestNotOpen)
    }

    fn apply(
        &self,
        thread_id: &str,
        change: impl FnOnce(&ReviewThreadDocument) -> Result<()>,
    ) -> Result<LocalReviewThreadMutationOutcome> {
        if let Err(error) = change(&self.document) {
            let refusal = match &error {
                Error::TeamDocument { reason } => document_refusal(reason),
                _ => None,
            };
            return refusal.map(refused).ok_or(error);
        }
        persist_scoped(self.store, &self.scope, &self.document)?;
        let (revision_oid, projection_failure) = if self.legacy_pending {
            match migrated_revision_oid(self.path, &self.record.id, &self.record) {
                Ok(revision_oid) => (revision_oid, None),
                Err(error) => (self.record.revision_oid.clone(), Some(projection_failure(error))),
            }
        } else {
            (self.record.revision_oid.clone(), None)
        };
        let thread = self
            .document
            .threads()?
            .into_iter()
            .find(|thread| thread.id == thread_id)
            .ok_or(Error::TeamDocument { reason: TeamDocumentRejection::MissingParent })?;
        Ok(LocalReviewThreadMutationOutcome::Updated {
            result: Box::new(LocalReviewThreadMutation {
                revision_oid: LocalPullRequestRevisionOid::new(revision_oid),
                thread: shared_thread(thread, &self.record.head_oid)?,
                projection: LocalPullRequestProjection::Current,
                projection_failure,
            }),
        })
    }
}
