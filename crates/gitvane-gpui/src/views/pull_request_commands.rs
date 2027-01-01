use std::collections::HashSet;
use std::path::Path;
use texts::errors::shown;

use gitvane_core::provider_adapter::ProviderCommentWrite;
use gpui::{AsyncApp, Context, Entity, WeakEntity};
use shared_errors::{Error, Result, TransportCause, local_network_hint};
use shared_types::provider::{ProviderMergeOptions, ProviderReviewerCandidate};

use crate::copy;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, MessageSeverity, push_failure};
use crate::model::{
    PullRequestBarAction, PullRequestBarState, PullRequestCommand, PullRequestCommandOutcome,
    ReviewCommand, ReviewerSearchOutcome, SubmitRoute, replay_held, snapshot_route,
};
use crate::runtime::{RepositoryRuntime, RuntimeFuture};
use crate::theme;

pub fn pull_request_command_work(
    runtime: &RepositoryRuntime,
    path: Option<&Path>,
    command: PullRequestCommand,
) -> Result<RuntimeFuture<PullRequestCommandOutcome>> {
    match command {
        PullRequestCommand::Action(request) => {
            let receipt = runtime.pull_request_action(request);
            Ok(Box::pin(async move { receipt.await.map(PullRequestCommandOutcome::from) }))
        }
        PullRequestCommand::Comment { request, .. } => {
            let receipt =
                runtime.write_provider_review_comment(ProviderCommentWrite::IssueComment(request));
            Ok(Box::pin(async move {
                let receipt = receipt.await?;
                Ok(if receipt.confirmed {
                    PullRequestCommandOutcome::Done
                } else {
                    PullRequestCommandOutcome::Uncertain(shown(&receipt.detail).to_owned())
                })
            }))
        }
        PullRequestCommand::Checkout(target) => {
            let path = path.ok_or_else(|| Error::Validation {
                reason: copy::PR_ACTION_NO_REPOSITORY.to_owned(),
            })?;
            let checkout = runtime.checkout_pull_request(path.to_path_buf(), target);
            Ok(Box::pin(async move {
                let checked_out = checkout.await?;
                let note = texts::outcomes::checked_out(
                    &checked_out.branch,
                    checked_out.taken_name.as_deref(),
                    &checked_out.head,
                    checked_out.maintainers_can_edit,
                );
                Ok(match note {
                    Some(note) => PullRequestCommandOutcome::Noted(note),
                    None => PullRequestCommandOutcome::Done,
                })
            }))
        }
        PullRequestCommand::Review(command) => {
            let ReviewCommand { submit, verdict, review, shown_drafts } = *command;
            let loading = runtime.load_review_drafts(review, Some(submit.expected_head.clone()));
            let runtime = runtime.clone();
            Ok(Box::pin(async move {
                let snapshot = loading.await?;
                let route = snapshot_route(
                    snapshot.binding.as_ref(),
                    snapshot.draft.as_ref(),
                    &submit,
                    verdict,
                    &HashSet::new(),
                );
                if let Some(rows) = route.changed_drafts(&shown_drafts)? {
                    return Ok(PullRequestCommandOutcome::DraftsChanged(rows));
                }
                match route {
                    SubmitRoute::Draft(plan) => {
                        let confirmed = runtime.submit_review_draft(*plan).await?;
                        confirmed.then_some(PullRequestCommandOutcome::Done).ok_or_else(|| {
                            Error::Validation { reason: copy::REVIEW_SUBMIT_UNCONFIRMED.to_owned() }
                        })
                    }
                    SubmitRoute::Plain => {
                        let repository = submit.repository.clone();
                        let number = submit.number;
                        let (pull_request_id, _) = runtime.queue_provider_review(submit).await?;
                        let report = runtime
                            .replay_pull_request_outbox(repository, pull_request_id, number)
                            .await?;
                        replay_held(report).map(|()| PullRequestCommandOutcome::Done)
                    }
                    SubmitRoute::Refused(reason) => {
                        Err(Error::Validation { reason: reason.to_owned() })
                    }
                }
            }))
        }
    }
}

fn no_connection_detail(error: &Error) -> Option<String> {
    match error {
        Error::Dispatch { source, .. } => no_connection_detail(source),
        Error::Transport {
            host,
            cause:
                cause @ (TransportCause::Dns | TransportCause::Unreachable | TransportCause::TimedOut),
            ..
        } => Some(format!(
            "{}{}",
            copy::pr_provider_unreachable(host),
            shown(local_network_hint(host, *cause))
        )),
        _ => None,
    }
}

pub fn spawn_pull_request_command<V: 'static>(
    command: &PullRequestCommand,
    work: RuntimeFuture<PullRequestCommandOutcome>,
    (jobs, messages): (Entity<BackgroundJobs>, Entity<MessageCentre>),
    bar: fn(&mut V) -> &mut PullRequestBarState,
    on_blocked: impl Fn(&mut V, &Error, &mut Context<V>) -> bool + 'static,
    settled: impl FnOnce(&mut V, bool, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) {
    let job_label = command.job_label();
    let failure_summary = command.failure_summary();
    let confirmation_required = matches!(command, PullRequestCommand::Comment { .. });
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        let outcome = track(&jobs, &messages, job_label, work, cx).await;
        let delivered = outcome.is_ok()
            && !matches!(outcome, Ok(PullRequestCommandOutcome::DraftsChanged(_)))
            && !(confirmation_required
                && matches!(outcome, Ok(PullRequestCommandOutcome::Uncertain(_))));
        let mut reopened = false;
        let blocked = if let Some(view) = this.upgrade() {
            view.update(cx, |view, cx| {
                let blocked = matches!(&outcome, Err(error) if on_blocked(view, error, cx));
                settled(view, delivered, cx);
                if let Ok(PullRequestCommandOutcome::DraftsChanged(rows)) = &outcome {
                    reopened = bar(view).reopen_verdict(rows.clone());
                }
                cx.notify();
                blocked
            })
        } else {
            false
        };
        if !blocked {
            messages.update(cx, |messages, cx| match outcome {
                Ok(PullRequestCommandOutcome::Done) => {}
                Ok(PullRequestCommandOutcome::Noted(note)) => messages.push_warning(note, cx),
                Ok(PullRequestCommandOutcome::DraftsChanged(_)) => {
                    if !reopened {
                        messages.push_warning(copy::REVIEW_DRAFTS_CHANGED_UNSENT, cx)
                    }
                }
                Ok(PullRequestCommandOutcome::Uncertain(detail)) => messages.push_severity(
                    MessageSeverity::Warning,
                    copy::PR_ACTION_UNCONFIRMED,
                    Some(detail),
                    None,
                    cx,
                ),
                Err(error) => match no_connection_detail(&error) {
                    Some(detail) => messages.push(failure_summary, Some(detail), cx),
                    None => messages.push_error(failure_summary, &error, cx),
                },
            });
        }
    })
    .detach();
}

pub fn spawn_sent_drafts<V: 'static>(
    revision: u64,
    command: ReviewCommand,
    runtime: &RepositoryRuntime,
    messages: Entity<MessageCentre>,
    bar: fn(&mut V) -> &mut PullRequestBarState,
    cx: &mut Context<V>,
) {
    let ReviewCommand { submit, verdict, review, .. } = command;
    let loading = runtime.load_review_drafts(review, Some(submit.expected_head.clone()));
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        let rows = loading.await.and_then(|snapshot| {
            snapshot_route(
                snapshot.binding.as_ref(),
                snapshot.draft.as_ref(),
                &submit,
                verdict,
                &HashSet::new(),
            )
            .sent_rows()
        });
        if let Some(view) = this.upgrade() {
            view.update(cx, |view, cx| {
                match rows {
                    Ok(rows) => bar(view).show_sent_drafts(revision, rows),
                    Err(error) => {
                        push_failure(&messages, copy::REVIEW_DRAFTS_COUNT_FAILED, &error, cx)
                    }
                }
                cx.notify();
            });
        }
    })
    .detach();
}

pub fn spawn_reviewer_search<V: 'static>(
    revision: u64,
    start: impl FnOnce() -> Result<RuntimeFuture<Vec<ProviderReviewerCandidate>>> + 'static,
    messages: Entity<MessageCentre>,
    bar: fn(&mut V) -> &mut PullRequestBarState,
    pick: fn(&mut V, PullRequestBarAction, &mut Context<V>),
    cx: &mut Context<V>,
) {
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        cx.background_executor().timer(theme::REVIEWER_SEARCH_DEBOUNCE).await;
        let Ok(true) = this.update(cx, |view, _| bar(view).is_current_reviewer_revision(revision))
        else {
            return;
        };
        let found = async { start()?.await }.await;
        if let Some(view) = this.upgrade() {
            view.update(cx, |view, cx| {
                match bar(view).finish_reviewer_search(revision, found) {
                    ReviewerSearchOutcome::Failed { error, queued_dropped } => {
                        messages.update(cx, |messages, cx| {
                            if let Some(error) = error {
                                messages.push_error(copy::PR_REVIEWER_SEARCH_FAILED, &error, cx);
                            }
                            if queued_dropped {
                                messages.push_warning(copy::PR_REVIEWER_QUEUE_DROPPED, cx);
                            }
                        });
                    }
                    ReviewerSearchOutcome::Resolved(login) => {
                        pick(view, PullRequestBarAction::PickReviewer(login), cx)
                    }
                    ReviewerSearchOutcome::Superseded | ReviewerSearchOutcome::Settled => {}
                }
                cx.notify();
            });
        }
    })
    .detach();
}

pub fn spawn_merge_options<V: 'static>(
    revision: u64,
    work: Result<RuntimeFuture<ProviderMergeOptions>>,
    messages: Entity<MessageCentre>,
    bar: fn(&mut V) -> &mut PullRequestBarState,
    cx: &mut Context<V>,
) {
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        let loaded = async { work?.await }.await;
        if let Some(view) = this.upgrade() {
            view.update(cx, |view, cx| {
                let provider = bar(view).merge_provider();
                if let Some(error) = bar(view).finish_merge_options(revision, loaded) {
                    push_failure(&messages, copy::pr_merge_options_failed(provider), &error, cx);
                }
                cx.notify();
            });
        }
    })
    .detach();
}
