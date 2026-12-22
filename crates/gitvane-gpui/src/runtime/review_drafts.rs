use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::cli_provider::{
    recover_interrupted_submission_for_checkout_impl, require_draft_for_checkout_impl,
};
use gitvane_core::review_analysis::{
    admitted_linked_review_repository, resolve_review_pull_request_id,
    resolve_review_repository_record,
};
use gitvane_core::review_drafts::{
    compute_anchor_context_hash_in_repository, confirm_review_draft_submission_impl,
    delete_draft_comment_impl, discard_review_draft_impl, load_review_draft_impl,
    reconcile_review_draft_submission_impl, reopen_unconfirmed_review_draft_impl,
    save_review_draft_impl, submit_review_draft_impl,
};
use gitvane_core::stack_journal::block_on;
use providers::contract::time::SystemClock;
use shared_errors::{Error, Result};
use shared_types::WorkspaceReview;
use shared_types::outbox::OutboxState;
use shared_types::review_draft_ipc::{
    AnchorContextHashRequest, AnchorStateDto, DraftCommentDto, ReviewDraftDto,
    ReviewDraftVerdictDto, SaveReviewDraftRequest, SubmitReviewDraftRequest,
};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::jobs::MutationInterruption;

use super::pull_request_checkout::ensure_pull_request_head;
use super::{RepositoryRuntime, RuntimeFuture, repository_text, run_on};
use crate::copy;
use crate::model::{
    DraftBinding, DraftCommentEdit, DraftRecoveryAction, DraftRecoveryRequest, DraftSave,
    DraftSnapshot, DraftSubmit, PullRequestCheckoutTarget,
};
use crate::pull_requests::now_seconds;

const ANCHOR_HASH_OPERATION: &str = "review_draft_anchor_hash";

fn refused(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn require_current_head(draft_head: &str, head: &str) -> Result<()> {
    if draft_head == head { Ok(()) } else { Err(refused(copy::REVIEW_DRAFT_HEAD_MOVED)) }
}

fn require_editable(state: OutboxState) -> Result<()> {
    if state == OutboxState::Queued { Ok(()) } else { Err(refused(copy::REVIEW_DRAFT_LOCKED)) }
}

async fn anchored_comment(
    binding: &DraftBinding,
    draft_id: &str,
    base_oid: &str,
    head_oid: &str,
    target: crate::model::CommentTarget,
    body: String,
) -> Result<DraftCommentDto> {
    let first =
        NonZeroU32::new(target.first).ok_or_else(|| refused(copy::REVIEW_DRAFT_LINE_INVALID))?;
    let line =
        NonZeroU32::new(target.line).ok_or_else(|| refused(copy::REVIEW_DRAFT_LINE_INVALID))?;
    let first_number =
        i32::try_from(target.first).map_err(|_| refused(copy::REVIEW_DRAFT_LINE_INVALID))?;
    let line_number =
        i32::try_from(target.line).map_err(|_| refused(copy::REVIEW_DRAFT_LINE_INVALID))?;
    let hash_request = AnchorContextHashRequest {
        repo_path: binding.repo_path.clone(),
        file_path: target.path.clone(),
        side: target.side,
        line_start: first,
        line_end: line,
        base_oid: base_oid.to_owned(),
        head_oid: head_oid.to_owned(),
    };
    let context_hash = run_blocking(ANCHOR_HASH_OPERATION, move || {
        compute_anchor_context_hash_in_repository(&hash_request)
    })
    .await?;
    Ok(DraftCommentDto {
        id: store::RecordId::generate()?.as_str().to_owned(),
        review_draft_id: draft_id.to_owned(),
        path: target.path,
        side: target.side,
        line_start: first_number,
        line_end: line_number,
        context_hash,
        body,
        anchor_head_oid: head_oid.to_owned(),
        anchor_state: AnchorStateDto::Fresh,
        updated_at: now_seconds()?,
    })
}

async fn save_request(store: &store::SqlStore, save: DraftSave) -> Result<SaveReviewDraftRequest> {
    let DraftSave { binding, base_oid, head_oid, edit } = save;
    let persisted = load_review_draft_impl(store, &binding.pull_request_id).await?;
    let mut request = match persisted {
        Some(draft) => {
            require_editable(draft.state)?;
            require_current_head(&draft.head_oid, &head_oid)?;
            SaveReviewDraftRequest {
                id: draft.id,
                pull_request_id: draft.pull_request_id,
                local_repository_id: draft.local_repository_id,
                worktree_id: draft.worktree_id,
                base_oid: draft.base_oid,
                head_oid: draft.head_oid,
                verdict: draft.verdict,
                body: draft.body,
                updated_at: now_seconds()?,
                revision: Some(draft.revision),
                comments: draft.comments,
            }
        }
        None => SaveReviewDraftRequest {
            id: store::RecordId::generate()?.as_str().to_owned(),
            pull_request_id: binding.pull_request_id.clone(),
            local_repository_id: binding.local_repository_id.clone(),
            worktree_id: None,
            base_oid: base_oid.ok_or_else(|| refused(copy::REVIEW_DRAFT_BASE_MISSING))?,
            head_oid: head_oid.clone(),
            verdict: ReviewDraftVerdictDto::Pending,
            body: String::new(),
            updated_at: now_seconds()?,
            revision: None,
            comments: Vec::new(),
        },
    };
    match edit {
        DraftCommentEdit::Add(target, body) => {
            let comment =
                anchored_comment(&binding, &request.id, &request.base_oid, &head_oid, target, body)
                    .await?;
            request.comments.push(comment);
        }
        DraftCommentEdit::Replace { id, body } => {
            let comment = request
                .comments
                .iter_mut()
                .find(|comment| comment.id == id)
                .ok_or_else(|| refused(copy::REVIEW_DRAFT_NOT_FOUND))?;
            comment.body = body;
            comment.updated_at = request.updated_at;
        }
    }
    Ok(request)
}

fn verdict_request(
    draft: ReviewDraftDto,
    verdict: ReviewDraftVerdictDto,
    body: String,
) -> Result<SaveReviewDraftRequest> {
    Ok(SaveReviewDraftRequest {
        id: draft.id,
        pull_request_id: draft.pull_request_id,
        local_repository_id: draft.local_repository_id,
        worktree_id: draft.worktree_id,
        base_oid: draft.base_oid,
        head_oid: draft.head_oid,
        verdict,
        body,
        updated_at: now_seconds()?,
        revision: Some(draft.revision),
        comments: draft.comments,
    })
}

impl RepositoryRuntime {
    pub fn load_review_drafts(&self, review: WorkspaceReview) -> RuntimeFuture<DraftSnapshot> {
        let providers = self.providers();
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let environment = providers?.environment;
            let store = environment.store();
            let provider = environment.provider();
            let (_, repository, _) =
                resolve_review_repository_record(&review, store, provider).await?;
            let scope = session.repository_scope();
            let Some((link, admission)) =
                admitted_linked_review_repository(&repository.id, store, &scope).await?
            else {
                return Ok(DraftSnapshot { binding: None, draft: None });
            };
            let pull_request_id = resolve_review_pull_request_id(&review, store, provider).await?;
            let draft = load_review_draft_impl(store, &pull_request_id).await?;
            let binding = DraftBinding {
                pull_request_id,
                local_repository_id: link.local_repository_id.as_str().to_owned(),
                repo_path: repository_text(admission.local())?.to_owned(),
            };
            Ok(DraftSnapshot { binding: Some(binding), draft })
        })
    }

    pub fn save_review_draft_comment(
        &self,
        review: WorkspaceReview,
        save: DraftSave,
    ) -> RuntimeFuture<ReviewDraftDto> {
        let providers = self.providers();
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let environment = providers?.environment;
            ensure_pull_request_head(
                session,
                PathBuf::from(&save.binding.repo_path),
                PullRequestCheckoutTarget {
                    connection_id: review.connection_id,
                    number: review.number,
                    head_branch: None,
                    expected_head: save.head_oid.clone(),
                },
            )
            .await?;
            let request = save_request(environment.store(), save).await?;
            save_review_draft_impl(environment.store(), request).await
        })
    }

    pub fn delete_review_draft_comment(&self, id: String) -> RuntimeFuture<bool> {
        let providers = self.providers();
        run_on(&self.handle, async move {
            let environment = providers?.environment;
            delete_draft_comment_impl(environment.store(), id).await
        })
    }

    pub fn submit_review_draft(&self, submit: DraftSubmit) -> RuntimeFuture<bool> {
        let providers = self.providers();
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let environment = providers?.environment;
            let DraftSubmit { binding, draft, repository, number, verdict, body, head_oid } =
                submit;
            require_current_head(&draft.head_oid, &head_oid)?;
            let saved =
                save_review_draft_impl(environment.store(), verdict_request(draft, verdict, body)?)
                    .await?;
            let store = Arc::clone(environment.store());
            let provider = Arc::clone(environment.provider());
            let path = PathBuf::from(binding.repo_path);
            let common = session.stack_identity(&path)?;
            let request =
                SubmitReviewDraftRequest { review_draft_id: saved.id, repository, number };
            session
                .stack_mutation(path, MutationInterruption::Unsupported, move |_, _| {
                    block_on(async {
                        require_draft_for_checkout_impl(&store, &common, &request.review_draft_id)
                            .await?;
                        let receipt =
                            submit_review_draft_impl(&store, &*provider, &SystemClock, request)
                                .await?;
                        Ok(receipt.confirmed)
                    })
                })
                .await
        })
    }

    pub fn recover_review_draft(
        &self,
        request: DraftRecoveryRequest,
    ) -> RuntimeFuture<Option<String>> {
        let providers = self.providers();
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let environment = providers?.environment;
            let DraftRecoveryRequest { binding, review_draft_id, action, repository, number } =
                request;
            let store = Arc::clone(environment.store());
            let provider = Arc::clone(environment.provider());
            let path = PathBuf::from(binding.repo_path);
            let common = session.stack_identity(&path)?;
            session
                .stack_mutation(path, MutationInterruption::Unsupported, move |_, _| {
                    block_on(async {
                        recover_interrupted_submission_for_checkout_impl(
                            &store,
                            &common,
                            &review_draft_id,
                            &SystemClock,
                        )
                        .await?;
                        match action {
                            DraftRecoveryAction::Confirm => {
                                confirm_review_draft_submission_impl(
                                    &store,
                                    review_draft_id,
                                    &SystemClock,
                                )
                                .await?;
                                Ok(None)
                            }
                            DraftRecoveryAction::Reopen => {
                                reopen_unconfirmed_review_draft_impl(
                                    &store,
                                    review_draft_id,
                                    &SystemClock,
                                )
                                .await?;
                                Ok(None)
                            }
                            DraftRecoveryAction::Discard => {
                                discard_review_draft_impl(&store, review_draft_id, &SystemClock)
                                    .await?;
                                Ok(None)
                            }
                            DraftRecoveryAction::Reconcile => {
                                let outcome = reconcile_review_draft_submission_impl(
                                    &store,
                                    &*provider,
                                    &SystemClock,
                                    SubmitReviewDraftRequest {
                                        review_draft_id,
                                        repository,
                                        number,
                                    },
                                )
                                .await?;
                                Ok(Some(outcome.detail))
                            }
                        }
                    })
                })
                .await
        })
    }
}
