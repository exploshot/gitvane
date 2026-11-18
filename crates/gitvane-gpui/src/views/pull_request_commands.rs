use std::path::Path;

use gpui::{AsyncApp, Context, Entity, WeakEntity};
use shared_errors::{Error, Result};

use crate::copy;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, MessageSeverity};
use crate::model::{PullRequestCommand, PullRequestCommandOutcome};
use crate::runtime::{RepositoryRuntime, RuntimeFuture};

pub type PullRequestCommandSettled<V> = fn(&mut V, bool, &mut Context<V>);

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
        PullRequestCommand::Checkout(target) => {
            let path = path.ok_or_else(|| Error::Validation {
                reason: copy::PR_ACTION_NO_REPOSITORY.to_owned(),
            })?;
            let checkout = runtime.checkout_pull_request(path.to_path_buf(), target);
            Ok(Box::pin(async move { checkout.await.map(|()| PullRequestCommandOutcome::Done) }))
        }
    }
}

pub fn spawn_pull_request_command<V: 'static>(
    command: &PullRequestCommand,
    work: RuntimeFuture<PullRequestCommandOutcome>,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    settled: PullRequestCommandSettled<V>,
    cx: &mut Context<V>,
) {
    let job_label = command.job_label();
    let failure_summary = command.failure_summary();
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        let outcome = track(&jobs, &messages, job_label, work, cx).await;
        let succeeded = matches!(outcome, Ok(PullRequestCommandOutcome::Done));
        messages.update(cx, |messages, cx| match outcome {
            Ok(PullRequestCommandOutcome::Done) => {}
            Ok(PullRequestCommandOutcome::Uncertain(detail)) => messages.push_severity(
                MessageSeverity::Warning,
                copy::PR_ACTION_UNCONFIRMED,
                Some(detail),
                None,
                cx,
            ),
            Err(error) => messages.push_error(failure_summary, &error, cx),
        });
        if let Some(view) = this.upgrade() {
            view.update(cx, |view, cx| {
                settled(view, succeeded, cx);
                cx.notify();
            });
        }
    })
    .detach();
}
