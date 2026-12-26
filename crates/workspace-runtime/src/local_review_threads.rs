use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::{
    CreateLocalReviewThreadRequest, DiffSide, ListLocalReviewThreadsRequest,
    LocalPullRequestRevisionOid, LocalReviewAnchorOutcome, LocalReviewAuthor, LocalReviewComment,
    LocalReviewThread, LocalReviewThreadListOutcome, LocalReviewThreadListing,
    LocalReviewThreadMutation, LocalReviewThreadMutationOutcome, LocalReviewThreadRefusal,
    ReplyLocalReviewThreadRequest, ResolveLocalReviewThreadRequest, ReviewAnchor,
};
use store::SqlStore;
use team_docs::{
    MAX_COMMENT_BODY_BYTES, MAX_COMMENTS_PER_THREAD, MAX_REVIEW_THREADS, ReviewThread,
    ReviewThreadDocument, ThreadAnchor, Threads,
};

use crate::branch_review::{ReviewScope, persist_scoped, scoped_name};
use crate::local_review_import::{
    author_name, comment_meta, import, malformed_record, migrated_revision_oid, migration_failure,
};

const NO_CURRENT_ANCHOR: &str = "no anchor for the current head";
pub(crate) const FILE_GONE: &str = "file no longer in the diff";

// Kept on this computer only: a shared document can claim any author and place.
fn own_digest(
    scope: &ReviewScope,
    thread_id: &str,
    (comment_id, body): (&str, &str),
    anchor: &ReviewAnchor,
) -> Result<String> {
    let name = scoped_name::<Threads>(scope);
    let place = ThreadAnchor::kept(anchor.clone()).encode()?;
    let parts = [name.as_str(), thread_id, comment_id, body, place.as_str()];
    let digest =
        parts.iter().fold(Sha256::new(), |hash, part| hash.chain_update(part).chain_update([0]));
    Ok(format!("{:x}", digest.finalize()))
}

pub(crate) fn keep_own_at(
    store: &SqlStore,
    scope: &ReviewScope,
    thread: &ReviewThread,
    (from, to): (&ReviewAnchor, &ReviewAnchor),
) -> Result<()> {
    for comment in &thread.comments {
        let written = (comment.id.as_str(), comment.body.as_str());
        let before = own_digest(scope, &thread.id, written, from)?;
        if store::is_own_review_comment(store, &before)? {
            let after = own_digest(scope, &thread.id, written, to)?;
            store::record_own_review_comment(store, &after)?;
        }
    }
    Ok(())
}

fn recorded(
    store: &SqlStore,
    scope: &ReviewScope,
    thread: &ReviewThread,
    anchor: &ReviewAnchor,
) -> Result<bool> {
    for comment in &thread.comments {
        let written = (comment.id.as_str(), comment.body.as_str());
        if store::is_own_review_comment(store, &own_digest(scope, &thread.id, written, anchor)?)? {
            return Ok(true);
        }
    }
    Ok(false)
}

// Another member's anchor never takes the place of one recorded here.
pub(crate) fn preferred_anchor<'thread>(
    store: &SqlStore,
    scope: &ReviewScope,
    thread: &ReviewThread,
    anchors: impl Iterator<Item = &'thread ThreadAnchor>,
) -> Result<Option<(&'thread ThreadAnchor, bool)>> {
    let mut first = None;
    for placed in anchors {
        if recorded(store, scope, thread, &placed.anchor)? {
            return Ok(Some((placed, true)));
        }
        first = first.or(Some(placed));
    }
    Ok(first.map(|placed| (placed, false)))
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
        let changed = self.changed_places()?;
        self.document.threads()?.into_iter().map(|thread| self.read(thread, &changed)).collect()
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
        let written = (request.comment_id.as_str(), request.body.as_str());
        self.remember(&request.thread_id, written, &anchor, &request.author)?;
        self.apply(&request.thread_id, |document| {
            document.open_thread(&request.thread_id, &ThreadAnchor::kept(anchor))?;
            document.add_comment(
                &request.thread_id,
                &request.comment_id,
                &author_name(&request.author),
                &request.body,
                &comment_meta(request.created_at, &request.author),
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
        let known = self.document.threads()?;
        if let Some(thread) = known.iter().find(|thread| thread.id == request.thread_id) {
            let (anchor, _) = self.placed(thread)?;
            let written = (request.comment_id.as_str(), request.body.as_str());
            self.remember(&request.thread_id, written, &anchor, &request.author)?;
        }
        self.apply(&request.thread_id, |document| {
            document.add_comment(
                &request.thread_id,
                &request.comment_id,
                &author_name(&request.author),
                &request.body,
                &comment_meta(request.created_at, &request.author),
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

    fn remember(
        &self,
        thread_id: &str,
        comment: (&str, &str),
        anchor: &ReviewAnchor,
        author: &LocalReviewAuthor,
    ) -> Result<()> {
        if *author != LocalReviewAuthor::Human {
            return Ok(());
        }
        let digest = own_digest(&self.scope, thread_id, comment, anchor)?;
        store::record_own_review_comment(self.store, &digest)
    }

    fn changed_places(&self) -> Result<Vec<(DiffSide, String)>> {
        let files =
            git_engine::diff_tree_to_tree(self.path, &self.record.base_oid, &self.record.head_oid)?;
        let places = files.into_iter().flat_map(|file| {
            let old = file.old_path.map(|path| (DiffSide::Old, path));
            old.into_iter().chain(file.new_path.map(|path| (DiffSide::New, path)))
        });
        Ok(places.collect())
    }

    fn placed(&self, thread: &ReviewThread) -> Result<(ReviewAnchor, LocalReviewAnchorOutcome)> {
        let head = &self.record.head_oid;
        let current = thread.anchors.iter().filter(|placed| placed.anchor.head_oid == *head);
        if let Some((placed, _)) = preferred_anchor(self.store, &self.scope, thread, current)? {
            return Ok((placed.anchor.clone(), placed.outcome.clone()));
        }
        let (stale, _) = preferred_anchor(self.store, &self.scope, thread, thread.anchors.iter())?
            .ok_or_else(malformed_record)?;
        if stale.is_unreadable() {
            return Ok((stale.anchor.clone(), stale.outcome.clone()));
        }
        let outcome = LocalReviewAnchorOutcome::Orphaned { reason: NO_CURRENT_ANCHOR.to_owned() };
        Ok((stale.anchor.clone(), outcome))
    }

    fn read(
        &self,
        thread: ReviewThread,
        changed: &[(DiffSide, String)],
    ) -> Result<LocalReviewThread> {
        let (anchor, placed_outcome) = self.placed(&thread)?;
        let in_diff =
            changed.iter().any(|(side, path)| *side == anchor.side && *path == anchor.file_path);
        let anchor_outcome = if in_diff || thread.anchors.iter().any(ThreadAnchor::is_unreadable) {
            placed_outcome
        } else {
            LocalReviewAnchorOutcome::Orphaned { reason: FILE_GONE.to_owned() }
        };
        let comments = thread
            .comments
            .into_iter()
            .map(|comment| {
                let meta = comment.meta.ok_or_else(malformed_record)?;
                let written = (comment.id.as_str(), comment.body.as_str());
                let digest = own_digest(&self.scope, &thread.id, written, &anchor)?;
                let author = match meta.kind {
                    LocalReviewAuthor::Human
                        if !store::is_own_review_comment(self.store, &digest)? =>
                    {
                        LocalReviewAuthor::Unverified
                    }
                    known => known,
                };
                Ok(LocalReviewComment {
                    author,
                    id: comment.id,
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
        persist_scoped(self.store, self.path, &self.scope, &self.document)?;
        let migrated = self
            .legacy_pending
            .then(|| migrated_revision_oid(self.path, &self.record.id, &self.record));
        let (revision_oid, projection_failure) = match migrated {
            Some(Ok(revision_oid)) => (revision_oid, None),
            Some(Err(error)) => (self.record.revision_oid.clone(), Some(migration_failure(&error))),
            None => (self.record.revision_oid.clone(), None),
        };
        let thread = self
            .document
            .threads()?
            .into_iter()
            .find(|thread| thread.id == thread_id)
            .ok_or_else(|| team_docs::rejected(TeamDocumentRejection::MissingParent))?;
        Ok(LocalReviewThreadMutationOutcome::Updated {
            result: Box::new(LocalReviewThreadMutation {
                revision_oid: LocalPullRequestRevisionOid::new(revision_oid),
                thread: self.read(thread, &self.changed_places()?)?,
                projection_failure,
            }),
        })
    }
}
