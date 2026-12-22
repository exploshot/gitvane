use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::cli_provider::{
    recover_interrupted_submission_for_checkout_impl, require_draft_comment_for_checkout_impl,
    require_draft_for_checkout_impl,
};
use gitvane_core::review_drafts::{
    apply_review_draft_anchors, compute_anchor_context_hash_in_repository,
    confirm_review_draft_submission_impl, delete_draft_comment_impl, discard_review_draft_impl,
    load_review_draft_impl, plan_review_draft_anchors, reopen_unconfirmed_review_draft_impl,
    resolve_planned_review_draft_anchors,
};
use providers::contract::time::SystemClock;
use providers::transport::SpendCaller;
use shared_errors::{Error, ErrorClass};
use shared_types::review_draft_ipc::{
    AnchorContextHashRequest, ReviewDraftReconciliationStatus, SubmitReviewDraftRequest,
};
use workspace_runtime::jobs::MutationInterruption;

use crate::commands::pr::linked_account;
use crate::commands::transport::TokenArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{REPOSITORY_PATH_NOT_UTF8, Target};
use crate::views;

use super::review::parse_payload;

const INVALID_ANCHOR_HASH: &str = "review anchor hash request is invalid";
const INVALID_RECONCILIATION: &str = "review reconciliation payload is invalid";
const NO_OPEN_DRAFT: &str = "the pull request has no open review draft\n";
const RECONCILE_SUBMISSION_COMMAND: &str = "review.draft.reconcile-submission";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum DraftLifecycleCommand {
    #[command(about = "Show the open review draft of a pull request and its revision")]
    Show {
        #[arg(long, value_parser = crate::parse_text, help = "Stored pull request of the draft")]
        pull_request_id: String,
    },
    #[command(about = "Delete a comment from a review draft")]
    DeleteComment {
        #[arg(long, value_parser = crate::parse_text, help = "Review draft to change")]
        review_draft_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Review comment to delete")]
        comment_id: String,
    },
    #[command(about = "Discard a review draft")]
    Discard {
        #[arg(long, value_parser = crate::parse_text, help = "Review draft to change")]
        review_draft_id: String,
    },
    #[command(about = "Confirm a review draft")]
    Confirm {
        #[arg(long, value_parser = crate::parse_text, help = "Review draft to change")]
        review_draft_id: String,
    },
    #[command(about = "Reopen a review draft")]
    Reopen {
        #[arg(long, value_parser = crate::parse_text, help = "Review draft to change")]
        review_draft_id: String,
    },
    #[command(about = "Calculate a review comment anchor hash")]
    AnchorHash {
        #[arg(long, value_parser = crate::parse_text, help = "JSON payload for this operation")]
        payload: String,
    },
    #[command(about = "Check the provider for a stuck review submission and settle the draft")]
    ReconcileSubmission {
        #[arg(long, value_parser = crate::parse_text, help = "JSON payload for this operation")]
        payload: String,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = "Reconcile a review draft with the current revision")]
    Reconcile {
        #[arg(long, value_parser = crate::parse_text, help = "Review draft to change")]
        review_draft_id: String,
    },
}

pub async fn run(command: DraftLifecycleCommand, target: &Target) -> Result<Output, Failure> {
    let local = target.local()?;
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let common = local.admission()?.common().to_path_buf();
    match command {
        DraftLifecycleCommand::Show { pull_request_id } => {
            let draft = load_review_draft_impl(&sql, &pull_request_id).await?;
            let text = match &draft {
                Some(draft) => {
                    require_draft_for_checkout_impl(&sql, &common, &draft.id).await?;
                    format!(
                        "{} {} ({} comments)\n",
                        views::sanitize(&draft.id),
                        draft.revision,
                        draft.comments.len()
                    )
                }
                None => NO_OPEN_DRAFT.to_owned(),
            };
            Output::new("review.draft.show", &draft, text)
        }
        DraftLifecycleCommand::DeleteComment { review_draft_id, comment_id } => {
            let sql = Arc::clone(&sql);
            let deleted = local
                .stack_mutation(MutationInterruption::Unsupported, move |_canonical, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(async {
                        require_draft_comment_for_checkout_impl(
                            &sql,
                            &common,
                            &review_draft_id,
                            &comment_id,
                        )
                        .await?;
                        delete_draft_comment_impl(&sql, comment_id).await
                    })
                })
                .await?;
            Output::new(
                "review.draft.delete-comment",
                &deleted,
                "review comment deleted\n".to_owned(),
            )
        }
        DraftLifecycleCommand::Discard { review_draft_id } => {
            let sql = Arc::clone(&sql);
            local
                .stack_mutation(MutationInterruption::Unsupported, move |_canonical, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(async {
                        recover_interrupted_submission_for_checkout_impl(
                            &sql,
                            &common,
                            &review_draft_id,
                            &SystemClock,
                        )
                        .await?;
                        discard_review_draft_impl(&sql, review_draft_id, &SystemClock).await
                    })
                })
                .await?;
            Output::new("review.draft.discard", &true, "review draft discarded\n".to_owned())
        }
        DraftLifecycleCommand::Confirm { review_draft_id } => {
            let sql = Arc::clone(&sql);
            local
                .stack_mutation(MutationInterruption::Unsupported, move |_canonical, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(async {
                        recover_interrupted_submission_for_checkout_impl(
                            &sql,
                            &common,
                            &review_draft_id,
                            &SystemClock,
                        )
                        .await?;
                        confirm_review_draft_submission_impl(&sql, review_draft_id, &SystemClock)
                            .await
                    })
                })
                .await?;
            Output::new(
                "review.draft.confirm",
                &true,
                "review draft submission confirmed\n".to_owned(),
            )
        }
        DraftLifecycleCommand::Reopen { review_draft_id } => {
            let sql = Arc::clone(&sql);
            local
                .stack_mutation(MutationInterruption::Unsupported, move |_canonical, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(async {
                        recover_interrupted_submission_for_checkout_impl(
                            &sql,
                            &common,
                            &review_draft_id,
                            &SystemClock,
                        )
                        .await?;
                        reopen_unconfirmed_review_draft_impl(&sql, review_draft_id, &SystemClock)
                            .await
                    })
                })
                .await?;
            Output::new("review.draft.reopen", &true, "review draft reopened\n".to_owned())
        }
        DraftLifecycleCommand::AnchorHash { payload } => {
            let mut request: AnchorContextHashRequest =
                parse_payload(&payload, INVALID_ANCHOR_HASH)?;
            request.repo_path = local
                .path()
                .to_str()
                .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?
                .to_owned();
            let hash = compute_anchor_context_hash_in_repository(&request)?;
            Output::new("review.draft.anchor-hash", &hash, format!("{}\n", views::sanitize(&hash)))
        }
        DraftLifecycleCommand::ReconcileSubmission { payload, token } => {
            let request: SubmitReviewDraftRequest =
                parse_payload(&payload, INVALID_RECONCILIATION)?;
            let linked = linked_account(&sql, local).await?;
            let connection =
                linked.connect(&sql, token.provider_token(&linked.profile)?, SpendCaller::Cli)?;
            let sql = Arc::clone(&sql);
            let outcome = local
                .stack_mutation(MutationInterruption::Unsupported, move |_canonical, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(async {
                        recover_interrupted_submission_for_checkout_impl(
                            &sql,
                            &common,
                            &request.review_draft_id,
                            &SystemClock,
                        )
                        .await?;
                        linked.reconcile_draft(&connection, &sql, &common, request).await
                    })
                })
                .await?;
            let text = format!("{}\n", views::sanitize(&outcome.detail));
            let settled = matches!(
                outcome.status,
                ReviewDraftReconciliationStatus::Submitted
                    | ReviewDraftReconciliationStatus::ReturnedToDraft
            );
            let output = Output::new(RECONCILE_SUBMISSION_COMMAND, &outcome, text)?;
            if settled { Ok(output) } else { Ok(output.with_exit_class(ErrorClass::Conflict)) }
        }
        DraftLifecycleCommand::Reconcile { review_draft_id } => {
            let sql = Arc::clone(&sql);
            let outcome = local
                .stack_mutation(MutationInterruption::Unsupported, move |canonical, context| {
                    context.checkpoint()?;
                    let workdir = canonical.to_str().ok_or_else(|| Error::Validation {
                        reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                    })?;
                    gitvane_core::stack_journal::block_on(async {
                        require_draft_for_checkout_impl(&sql, &common, &review_draft_id).await?;
                        let plan = plan_review_draft_anchors(&sql, review_draft_id).await?;
                        let validated = resolve_planned_review_draft_anchors(workdir, &plan)?;
                        apply_review_draft_anchors(&sql, plan, validated, &SystemClock).await
                    })
                })
                .await?;
            let text = outcome
                .outcomes
                .iter()
                .map(|item| views::sanitize(&format!("{item:?}")))
                .collect::<Vec<_>>()
                .join("\n");
            Output::new("review.draft.reconcile", &outcome, text)
        }
    }
}
