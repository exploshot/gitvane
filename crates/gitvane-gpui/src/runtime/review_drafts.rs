use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::cli_provider::recover_interrupted_submission_for_checkout_impl;
use gitvane_core::review_analysis::{
    admitted_linked_review_repository, resolve_review_pull_request_id,
    resolve_review_repository_record,
};
use gitvane_core::review_checkout::{
    DraftSubmission, fetch_recorded_base, submit_review_draft_for_checkout,
};
use gitvane_core::review_drafts::{
    DraftChange, DraftLines, DraftPlace, REVIEW_DRAFT_HEAD_MOVED, change_review_draft_impl,
    confirm_review_draft_submission_impl, delete_draft_comment_impl, discard_review_draft_impl,
    load_review_draft_impl, reconcile_review_draft_submission_impl,
    reopen_unconfirmed_review_draft_impl, settle_review_draft,
};
use gitvane_core::stack_journal::block_on;
use providers::contract::time::SystemClock;
use shared_errors::{Error, Result};
use shared_types::WorkspaceReview;
use shared_types::review_draft_ipc::{AnchorStateDto, ReviewDraftDto, SubmitReviewDraftRequest};
use store::SqlStore;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::jobs::MutationInterruption;

use super::pull_request_checkout::ensure_pull_request_head;
use super::{RepositoryRuntime, RuntimeFuture, repository_text, run_on};
use crate::copy;
use crate::model::{
    DraftBinding, DraftCommentEdit, DraftRecoveryAction, DraftRecoveryRequest, DraftSave,
    DraftSnapshot, DraftSubmit, PullRequestCheckoutTarget,
};

fn draft_change(edit: DraftCommentEdit) -> DraftChange {
    match edit {
        DraftCommentEdit::Add(target, body) => DraftChange::Add(
            DraftLines {
                path: target.path,
                side: target.side,
                first: target.first,
                line: target.line,
            },
            body,
        ),
        DraftCommentEdit::Replace { id, body } => DraftChange::Replace { id, body, revision: None },
    }
}

fn commit_missing(error: Error) -> Error {
    match error {
        Error::RevisionNotFound { .. } => {
            Error::ReviewHeadChanged { reason: copy::REVIEW_DRAFT_COMMIT_MISSING.to_owned() }
        }
        other => other,
    }
}

async fn settle_drafts(
    session: Arc<DashboardSession>,
    store: &Arc<SqlStore>,
    connection_id: String,
    number: u64,
    binding: &DraftBinding,
    shown_head: Option<&str>,
    draft: Option<&ReviewDraftDto>,
) -> Result<Option<ReviewDraftDto>> {
    let Some(draft) = draft else {
        return Ok(None);
    };
    let stale = draft.comments.iter().any(|c| c.anchor_state == AnchorStateDto::Stale);
    let needed = stale.then_some(draft.head_oid.as_str());
    let shown = shown_head.filter(|shown| needed != Some(*shown));
    let mut shown_missing = false;
    for head in needed.into_iter().chain(shown) {
        let fetched = ensure_pull_request_head(
            Arc::clone(&session),
            PathBuf::from(&binding.repo_path),
            PullRequestCheckoutTarget {
                connection_id: connection_id.clone(),
                number,
                head_branch: None,
                expected_head: head.to_owned(),
            },
        )
        .await;
        match fetched {
            Err(Error::RevisionNotFound { .. } | Error::ReviewHeadChanged { .. }) => {
                shown_missing |= shown == Some(head);
            }
            other => other?,
        }
    }
    let DraftBinding { pull_request_id, repo_path, .. } = binding;
    let path = PathBuf::from(repo_path);
    let fetched = fetch_recorded_base(&session, store, path, &draft.id, &[]).await;
    let settled =
        settle_review_draft(store, &SystemClock, repo_path, pull_request_id, shown_head).await;
    fetched?;
    settled.map_err(commit_missing)?;
    if shown_missing {
        return Err(Error::ReviewHeadChanged {
            reason: copy::REVIEW_DRAFT_COMMIT_MISSING.to_owned(),
        });
    }
    load_review_draft_impl(store, pull_request_id).await
}

impl RepositoryRuntime {
    pub fn load_review_drafts(
        &self,
        review: WorkspaceReview,
        shown_head: Option<String>,
    ) -> RuntimeFuture<DraftSnapshot> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let environment = providers?.environment;
            let store = environment.store();
            let provider = environment.provider();
            let (_, repository, _) =
                resolve_review_repository_record(&review, store, provider).await?;
            let scope = session.repository_scope();
            let Some((link, admission)) =
                admitted_linked_review_repository(&repository.id, store, &scope).await?
            else {
                return Ok(DraftSnapshot { binding: None, draft: None, unsettled: None });
            };
            let pull_request_id = resolve_review_pull_request_id(&review, store, provider).await?;
            let draft = load_review_draft_impl(store, &pull_request_id).await?;
            let binding = DraftBinding {
                pull_request_id,
                local_repository_id: link.local_repository_id.as_str().to_owned(),
                repo_path: repository_text(admission.local())?.to_owned(),
            };
            let settled = settle_drafts(
                session,
                environment.store(),
                review.connection_id,
                review.number,
                &binding,
                shown_head.as_deref(),
                draft.as_ref(),
            )
            .await;
            let (draft, unsettled) = match settled {
                Ok(Some(settled)) => (Some(settled), None),
                Ok(None) => (draft, None),
                Err(error) => {
                    let kept =
                        load_review_draft_impl(environment.store(), &binding.pull_request_id);
                    (kept.await?, Some(error))
                }
            };
            Ok(DraftSnapshot { binding: Some(binding), draft, unsettled })
        })
    }

    pub fn save_review_draft_comment(
        &self,
        review: WorkspaceReview,
        save: DraftSave,
    ) -> RuntimeFuture<ReviewDraftDto> {
        let providers = self.providers();
        self.on_session(move |session| async move {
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
            .await
            .map_err(commit_missing)?;
            let DraftSave { binding, base_oid, head_oid, anchor_base, edit } = save;
            let place = DraftPlace {
                pull_request_id: binding.pull_request_id,
                local_repository_id: binding.local_repository_id,
                repo_path: binding.repo_path,
                base_oid,
                head_oid,
                anchor_base,
            };
            change_review_draft_impl(environment.store(), &SystemClock, place, draft_change(edit))
                .await
                .map_err(commit_missing)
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
        self.on_session(move |session| async move {
            let environment = providers?.environment;
            let DraftSubmit {
                binding,
                draft,
                repository,
                number,
                verdict,
                body,
                head_oid,
                on_file,
            } = submit;
            if draft.head_oid != head_oid {
                return Err(Error::ReviewHeadChanged {
                    reason: REVIEW_DRAFT_HEAD_MOVED.to_owned(),
                });
            }
            let submission = DraftSubmission {
                path: PathBuf::from(binding.repo_path),
                draft,
                verdict,
                body,
                repository,
                number,
                on_file,
            };
            submit_review_draft_for_checkout(
                &session,
                Arc::clone(environment.store()),
                Arc::clone(environment.provider()),
                submission,
                || Ok(()),
            )
            .await
        })
    }

    pub fn recover_review_draft(
        &self,
        request: DraftRecoveryRequest,
    ) -> RuntimeFuture<Option<String>> {
        let providers = self.providers();
        self.on_session(move |session| async move {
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
