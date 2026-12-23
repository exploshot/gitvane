use std::path::{Path, PathBuf};
use std::rc::Rc;

use gitvane_core::remote_routing::is_outcome_unknown;
use gpui::{App, AsyncApp, Context, Entity, WeakEntity};
use shared_errors::{Error, Result, StackRejection};
use shared_types::{JobId, PullStatus, RemoteEntry, RepositoryCommandOptions};
use workspace_runtime::jobs::named_job_for_scope;
use workspace_runtime::transport::TransportResult;

use super::operations::push_note;
use super::{LoadKind, RepositoryState, RepositoryView};
use crate::copy;
use crate::jobs::{
    BackgroundJobs, JobCanceller, JobOutcome, is_endpoint_unsupported, is_superseded, settle, track,
};
use crate::messages::{MessageCentre, MessageSeverity, deliver_from_task, failure_detail};
use crate::model::{
    CommandAction, CommandKind, CommandPlan, CommandRefusal, CommandReport, command_unavailable,
};
use crate::organisms::RemoteHandler;
use crate::runtime::RepositoryRuntime;

const PULL_SCHEDULER_JOB: &str = "repository-pull";

impl RepositoryView {
    pub(super) fn load_command_options(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.command_options(self.path.clone());
        self.spawn_single_flight(
            LoadKind::CommandOptions,
            copy::JOB_LOADING_COMMAND_OPTIONS,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(options) => {
                    view.commands.set_options(options);
                    cx.notify();
                }
                Err(error) if is_endpoint_unsupported(&error) => {}
                Err(error) => {
                    view.report_command_error(copy::COMMAND_OPTIONS_LOAD_FAILED, &error, cx)
                }
            },
        );
    }

    fn reload_remotes(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.load_remotes(self.path.clone());
        self.spawn_loading(copy::JOB_LOADING_REMOTES, loading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(remotes) => {
                    view.management.set_remotes(remotes.clone());
                    if let RepositoryState::Ready(data) = &mut view.state {
                        data.remotes = remotes;
                        view.data_revision += 1;
                    }
                    cx.notify();
                }
                Err(error) => view.report_command_error(copy::REMOTES_LOAD_FAILED, &error, cx),
            }
        });
    }

    pub(super) fn command_context(&self) -> Option<(Vec<RemoteEntry>, Option<String>)> {
        match &self.state {
            RepositoryState::Ready(data) => {
                Some((data.remotes.clone(), data.current_branch().map(str::to_owned)))
            }
            _ => None,
        }
    }

    pub(super) fn command_action(&mut self, action: CommandAction, cx: &mut Context<Self>) {
        let Some((remotes, branch)) = self.command_context() else {
            return;
        };
        match action {
            CommandAction::Run(kind) => {
                match self.commands.run(kind, &remotes, branch.as_deref()) {
                    Ok(plan) => self.spawn_command(vec![plan], None, cx),
                    Err(refusal) => self.refuse_command(refusal, cx),
                }
            }
            CommandAction::CancelPull => {
                if let Some(job) = self.commands.pull_job() {
                    self.jobs.update(cx, |jobs, cx| jobs.cancel(job, cx));
                }
            }
            CommandAction::Options(kind) => {
                if self.commands.open().is_none() {
                    self.close_panels();
                }
                if let Err(refusal) = self.commands.toggle(kind) {
                    self.refuse_command(refusal, cx);
                }
            }
            CommandAction::TogglePrune => self.commands.toggle_prune(),
            CommandAction::ToggleTags => self.commands.toggle_tags(),
            CommandAction::ToggleNoVerify => self.commands.toggle_no_verify(),
            CommandAction::SetPolicy(policy) => self.commands.set_policy(policy),
            CommandAction::Close => self.commands.close(),
            CommandAction::Retry => self.reload_remotes(cx),
            CommandAction::Submit => match self.commands.submit(&remotes, branch.as_deref()) {
                Some(Ok((options, plan))) => self.spawn_command(vec![plan], Some(options), cx),
                Some(Err(refusal)) => self.refuse_command(refusal, cx),
                None => {}
            },
        }
        cx.notify();
    }

    pub(super) fn push_committed(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some((remotes, current)) = self.command_context() else {
            return;
        };
        let branch = match path == self.path {
            true => current,
            false => match &self.state {
                RepositoryState::Ready(data) => data.worktree_branch(&path),
                _ => None,
            },
        };
        match self.commands.run(CommandKind::Push, &remotes, branch.as_deref()) {
            Ok(plan) => self.spawn_command_at(path, vec![plan], None, cx),
            Err(refusal) => self.refuse_command(refusal, cx),
        }
        cx.notify();
    }

    pub(super) fn fetch_remotes(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        match self.commands.fetch_remotes(&names) {
            Ok(plans) => self.spawn_command(plans, None, cx),
            Err(refusal) => self.refuse_command(refusal, cx),
        }
        cx.notify();
    }

    pub(super) fn warn(
        &self,
        summary: &'static str,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(MessageSeverity::Warning, summary, detail, None, cx)
        });
    }

    fn refuse_command(&mut self, refusal: CommandRefusal, cx: &mut Context<Self>) {
        self.warn(refusal.line(), None, cx);
    }

    fn report_command_error(
        &mut self,
        summary: &'static str,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        self.report_command_failure(summary, None, error, cx);
    }

    fn report_command_failure(
        &mut self,
        summary: &'static str,
        remote: Option<&str>,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = command_unavailable(error) {
            self.mark_unavailable(reason, cx);
        }
        if !is_superseded(error) {
            let detail = match remote {
                Some(remote) => copy::remote_failure_detail(remote, error),
                None => failure_detail(error),
            };
            push_note(&self.messages, summary, Some(detail), cx);
        }
        cx.notify();
    }

    fn spawn_command(
        &mut self,
        plans: Vec<CommandPlan>,
        save: Option<RepositoryCommandOptions>,
        cx: &mut Context<Self>,
    ) {
        self.spawn_command_at(self.path.clone(), plans, save, cx);
    }

    pub(super) fn spawn_command_at(
        &mut self,
        path: PathBuf,
        plans: Vec<CommandPlan>,
        save: Option<RepositoryCommandOptions>,
        cx: &mut Context<Self>,
    ) {
        let saving =
            save.map(|options| self.runtime.set_command_options(self.path.clone(), options));
        let scheduler_job = match plans
            .iter()
            .any(|plan| plan.kind == CommandKind::Pull)
            .then(|| named_job_for_scope(PULL_SCHEDULER_JOB, &path))
            .transpose()
        {
            Ok(job) => job,
            Err(error) => {
                self.commands.finish();
                if let Some(pull_plan) = plans.iter().find(|plan| plan.kind == CommandKind::Pull) {
                    self.finish_rejected_pull(pull_plan, &Err(error.clone()), true, false, cx);
                }
                self.report_command_error(CommandKind::Pull.failure(&error), &error, cx);
                return;
            }
        };
        let pull_job = scheduler_job.clone().map(|scheduler_job| {
            let canceller =
                pull_canceller(self.runtime.clone(), self.messages.clone(), scheduler_job);
            self.jobs.update(cx, |jobs, cx| {
                jobs.start_cancellable(CommandKind::Pull.job(), canceller, cx)
            })
        });
        self.commands.set_pull_job(pull_job);
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let saved = match saving {
                Some(saving) => {
                    track(&jobs, &messages, copy::JOB_SAVING_COMMAND_OPTIONS, saving, cx)
                        .await
                        .map(|_| ())
                }
                None => Ok(()),
            };
            if let Err(error) = saved {
                if let Some(job) = pull_job {
                    settle(&jobs, &messages, job, JobOutcome::Failed, cx);
                }
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| {
                        view.commands.finish();
                        view.report_command_error(copy::COMMAND_OPTIONS_SAVE_FAILED, &error, cx)
                    });
                }
                return;
            }
            let mut settled = Vec::new();
            for plan in plans {
                let step = TransportStep {
                    runtime: &runtime,
                    path: &path,
                    pull_job,
                    scheduler_job: scheduler_job.as_ref(),
                };
                let (outcome, warning) = step.run(&plan, &jobs, &messages, cx).await;
                let stop = (outcome.is_err() && plan.kind != CommandKind::Fetch)
                    || matches!(&outcome, Ok(TransportResult::Pull(pull)) if !matches!(pull.status,
                        PullStatus::UpToDate | PullStatus::FastForwarded | PullStatus::Merged | PullStatus::Rebased));
                let remote_changed = matches!(&outcome, Ok(TransportResult::Pull(pull))
                    if pull.refusal_reason == Some(shared_types::PullRefusalReason::RemoteChanged));
                let outcome = outcome.and_then(|result| plan.report(result));
                let stop = stop || (plan.kind == CommandKind::Pull && outcome.is_err());
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| {
                        view.finish_rejected_pull(&plan, &outcome, stop, remote_changed, cx)
                    });
                }
                settled.push((plan, outcome, warning));
                if stop {
                    break;
                }
            }
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.finish_commands(&path, settled, cx));
            }
        })
        .detach();
    }

    fn finish_commands(
        &mut self,
        path: &Path,
        settled: Vec<SettledCommand>,
        cx: &mut Context<Self>,
    ) {
        self.commands.finish();
        let mut reload = false;
        for (plan, outcome, credential_warning) in settled {
            reload |= self.finish_command(path, &plan, outcome, credential_warning, cx);
        }
        if reload {
            self.reload(cx);
        }
        cx.notify();
    }

    fn finish_command(
        &mut self,
        path: &Path,
        plan: &CommandPlan,
        outcome: Result<CommandReport>,
        credential_warning: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(detail) = credential_warning {
            self.warn(copy::CREDENTIAL_WARNING, Some(detail), cx);
        }
        if outcome.as_ref().err().is_some_and(Error::is_job_cancelled) {
            self.warn(copy::PULL_CANCELLED, None, cx);
            return false;
        }
        if outcome.as_ref().err().is_some_and(is_outcome_unknown) {
            self.warn(copy::TRANSPORT_OUTCOME_UNKNOWN, None, cx);
            return true;
        }
        match outcome {
            Ok(report) => {
                if plan.kind == CommandKind::Pull {
                    self.commands.record_pull_outcome(plan.branch(), &report);
                }
                self.messages.update(cx, |messages, cx| {
                    messages.push_lines(report.tone, report.summary, &report.details, cx)
                });
                true
            }
            Err(error) => {
                if plan.kind == CommandKind::Push
                    && matches!(
                        error,
                        Error::PushNonFastForward { .. }
                            | Error::PushOverwriteRefused { .. }
                            | Error::Stack { reason: StackRejection::ExpectedTipMismatch { .. } }
                    )
                {
                    self.explain_rejected_push(path.to_path_buf(), plan.clone(), cx);
                    return false;
                }
                let remote = plan.remote().filter(|_| plan.kind == CommandKind::Fetch);
                self.report_command_failure(plan.kind.failure(&error), remote, &error, cx);
                false
            }
        }
    }

    pub(super) fn choose_remote(&mut self, name: &str, cx: &mut Context<Self>) {
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        if let Err(refusal) = self.commands.choose_remote(&data.remotes, name) {
            self.refuse_command(refusal, cx);
        }
        cx.notify();
    }

    pub(super) fn remote_handler(&self, cx: &mut Context<Self>) -> RemoteHandler {
        let entity = cx.entity();
        Rc::new(move |name: String, cx: &mut App| {
            entity.update(cx, |view, cx| view.choose_remote(&name, cx))
        })
    }
}

type SettledCommand = (CommandPlan, Result<CommandReport>, Option<String>);

struct TransportStep<'a> {
    runtime: &'a RepositoryRuntime,
    path: &'a Path,
    pull_job: Option<u64>,
    scheduler_job: Option<&'a JobId>,
}

impl TransportStep<'_> {
    async fn run(
        &self,
        plan: &CommandPlan,
        jobs: &Entity<BackgroundJobs>,
        messages: &Entity<MessageCentre>,
        cx: &mut AsyncApp,
    ) -> (Result<TransportResult>, Option<String>) {
        let started = match self.pull_job.filter(|_| plan.kind == CommandKind::Pull) {
            Some(job) => job,
            None => jobs.update(cx, |jobs, cx| jobs.start(plan.kind.job(), cx)),
        };
        let scheduler_job = self.scheduler_job.filter(|_| plan.kind == CommandKind::Pull).cloned();
        let settlement = self
            .runtime
            .transport(self.path.to_path_buf(), plan.operation.clone(), scheduler_job)
            .await;
        let (outcome, warning) = match settlement {
            Ok(settlement) => (settlement.result, settlement.warning),
            Err(error) => (Err(error), None),
        };
        settle(jobs, messages, started, job_outcome(&outcome), cx);
        (outcome, warning)
    }
}

fn job_outcome(outcome: &Result<TransportResult>) -> JobOutcome {
    match outcome {
        Ok(TransportResult::Pull(pull)) if pull.status == PullStatus::Cancelled => {
            JobOutcome::Cancelled
        }
        Ok(_) => JobOutcome::Finished,
        Err(error) if error.is_job_cancelled() => JobOutcome::Cancelled,
        Err(_) => JobOutcome::Failed,
    }
}

fn pull_canceller(
    runtime: RepositoryRuntime,
    messages: Entity<MessageCentre>,
    scheduler_job: JobId,
) -> JobCanceller {
    Rc::new(move |_, cx: &mut App| {
        let cancelling = runtime.cancel_job(scheduler_job.clone());
        let messages = messages.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            if let Err(error) = cancelling.await {
                deliver_from_task(&messages, copy::PULL_CANCEL_FAILED, Some(error.to_string()), cx);
            }
        })
        .detach();
    })
}
