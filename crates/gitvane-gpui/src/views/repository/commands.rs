use crate::messages::{
    CommandFailure, MessageCentre, MessageSeverity, ToastAction, command_failure,
    deliver_from_task, push_note, push_severity,
};
use crate::model::{FetchHistory, Listing, times::epoch_seconds};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};
use texts::Caption;
use texts::Label;

use gitvane_core::remote_routing::is_outcome_unknown;
use gpui::{App, AsyncApp, Context, Entity, WeakEntity};
use shared_errors::{Error, PUSH_NAME_MISMATCH_CODE, Result, StackRejection};
use shared_types::automatic_fetch::AutomaticFetchChoice;
use shared_types::{
    FetchRequest, JobId, MissingContents, PullStatus, PushRefspecRequest, RefKind, RemoteEntry,
    RepositoryCommandOptions,
};
use workspace_runtime::jobs::{named_job_for_request, named_job_for_scope};
use workspace_runtime::transport::{TransportOperation, TransportResult};

use super::lfs_push::LfsResend;
use super::{DiffSlot, LoadKind, PushedRef, RepositoryEvent, RepositoryState, RepositoryView};
use crate::copy;
use crate::jobs::{
    BackgroundJobs, JobCanceller, JobOutcome, describe, discard, is_endpoint_unsupported,
    is_superseded, settle, track,
};
use crate::model::{
    CommandAction, CommandKind, CommandPlan, CommandRefusal, CommandReport, PushQuestion,
    RepositoryData, command_unavailable, repository_name,
};
use crate::organisms::RemoteHandler;
use crate::runtime::RepositoryRuntime;

const TRANSPORT_PROGRESS_POLL: Duration = Duration::from_millis(250);
const PULL_SCHEDULER_JOB: &str = "repository-pull";

impl RepositoryView {
    pub fn automatic_fetch_remotes(&self) -> Vec<(PathBuf, String)> {
        let RepositoryState::Ready(data) = &self.state else {
            return Vec::new();
        };
        data.common_directory
            .as_ref()
            .zip(data.fetch_status.listed())
            .into_iter()
            .flat_map(|(common, status)| {
                status.remotes.iter().map(|remote| (common.clone(), remote.clone()))
            })
            .collect()
    }

    pub fn refresh_fetch_status(&mut self, cx: &mut Context<Self>) {
        if self.kind().is_lore() {
            return;
        }
        self.refresh_fetch_choices(cx);
        if !self.fetch_status_read.request() {
            return;
        }
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.read_fetch_status(cx));
            }
        });
    }

    fn read_fetch_status(&mut self, cx: &mut Context<Self>) {
        self.fetch_status_read.start();
        let reading = self.runtime.read_operation(
            self.path.clone(),
            workspace_runtime::reads::ReadOperation::AutomaticFetchStatus {},
            workspace_runtime::reads::ReadResult::into_automatic_fetch_status,
        );
        self.spawn_restore(reading, cx, |view, outcome, cx| {
            if view.fetch_status_read.finish() {
                view.refresh_fetch_status(cx);
            }
            if outcome.as_ref().is_err_and(is_superseded) {
                return;
            }
            if let RepositoryState::Ready(data) = &mut view.state {
                let status = Listing::from_read(outcome);
                let changed = status.listed() != data.fetch_status.listed()
                    || status.failure().map(ToString::to_string)
                        != data.fetch_status.failure().map(ToString::to_string);
                data.fetch_status = status;
                if changed {
                    cx.notify();
                }
            }
        });
    }

    pub fn start_automatic_fetch(
        &mut self,
        key: (PathBuf, String),
        prune: bool,
        cx: &mut Context<Self>,
    ) {
        let state = cx.default_global::<FetchHistory>().0.entry(key.clone()).or_default();
        state.last_start = Some(epoch_seconds(SystemTime::now()));
        state.running = true;
        let choice = self.fetch_choices.get(&key.1);
        state.consented |= matches!(choice, Some(AutomaticFetchChoice::Allowed { .. }));
        let request = FetchRequest {
            remote_name: key.1.clone(),
            refspecs: Vec::new(),
            prune,
            download_tags: false,
        };
        let fetching = self.runtime.automatic_fetch(self.path.clone(), request);
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        let target = self.fetch_remote_target(&key.0, &key.1, cx);
        let id = jobs.update(cx, |jobs, cx| jobs.start_routine(copy::JOB_AUTOMATIC_FETCHING, cx));
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let (result, warning) = match fetching.await {
                Ok(settled) => {
                    (settled.result.and_then(TransportResult::into_fetch_remote), settled.warning)
                }
                Err(error) => (Err(error), None),
            };
            discard(&jobs, &messages, id, cx);
            let announce = cx.update(|cx| {
                cx.default_global::<FetchHistory>()
                    .0
                    .entry(key.clone())
                    .or_default()
                    .finish(epoch_seconds(SystemTime::now()), result.as_ref().map(|_| ()))
            });
            if warning.is_some() {
                deliver_from_task(&messages, copy::CREDENTIAL_WARNING, warning, cx);
            }
            if let Err(error) = &result
                && announce
            {
                cx.update(|cx| target.failed(error, cx));
            }
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.refresh_fetch_status(cx);
                    cx.notify();
                    if result.is_ok_and(|outcome| !outcome.updates.is_empty()) {
                        view.reload(cx);
                    }
                });
            }
        })
        .detach();
    }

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
                    view.show_fetch_choices();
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

    fn show_changed_target(
        &mut self,
        plan: &CommandPlan,
        target: PushRefspecRequest,
        cx: &mut Context<Self>,
    ) {
        self.commands.set_push_target(Ok(target));
        if let Err(refusal) = self.commands.reopen_push(plan.skips_hooks()) {
            self.refuse_command(refusal, cx);
        }
        self.warn(copy::PUSH_TARGET_CHANGED, None, cx);
        cx.notify();
    }

    fn push_question(&self, path: &Path, plan: &CommandPlan) -> Option<PushQuestion> {
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let local = data.branches.iter().find(|branch| {
            matches!(branch.kind, RefKind::LocalBranch)
                && Some(branch.name.as_str()) == plan.branch()
        })?;
        let tracked = local.upstream.as_deref().or(local.upstream_gone.as_deref())?;
        data.remotes.iter().find_map(|remote| {
            let upstream = tracked.strip_prefix(&remote.name)?.strip_prefix('/')?;
            Some(PushQuestion {
                remote: remote.name.clone(),
                upstream: upstream.to_owned(),
                local: local.name.clone(),
                path: path.to_path_buf(),
                plan: plan.clone(),
            })
        })
    }

    pub(super) fn branch_name<'a>(&'a self, data: &'a RepositoryData) -> Option<&'a str> {
        match self.kind().is_lore() {
            true => self.working.branch(),
            false => data.current_branch(),
        }
    }

    pub(super) fn command_context(&self) -> Option<(Vec<RemoteEntry>, Option<String>)> {
        match &self.state {
            RepositoryState::Ready(data) => {
                Some((data.remotes.clone(), self.branch_name(data).map(str::to_owned)))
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
                let planned = match (kind, &branch, remotes.as_slice()) {
                    (CommandKind::Push, Some(branch), [only]) if self.kind().is_lore() => {
                        self.commands.push_to(&only.name, &remotes, branch)
                    }
                    _ => self.commands.run(kind, &remotes, branch.as_deref()),
                };
                match planned {
                    Ok(plan) => self.spawn_command(vec![plan], None, cx),
                    Err(refusal) => self.refuse_command(refusal, cx),
                }
            }
            CommandAction::Unshallow => {
                match self.commands.unshallow(&remotes, branch.as_deref()) {
                    Ok(plan) => self.spawn_command(vec![plan], None, cx),
                    Err(refusal) => self.refuse_command(refusal, cx),
                }
            }
            CommandAction::CancelPull => {
                if let Some(job) = self.commands.pull_job {
                    self.jobs.update(cx, |jobs, cx| jobs.cancel(job, cx));
                }
            }
            CommandAction::Options(kind) => {
                let ready = self.commands.open().is_some() || self.close_panels(cx);
                if ready && let Err(refusal) = self.commands.toggle(kind) {
                    self.refuse_command(refusal, cx);
                }
            }
            CommandAction::TogglePrune => self.commands.toggle_prune(),
            CommandAction::ToggleTags => self.commands.toggle_tags(),
            CommandAction::ToggleNoVerify => self.commands.toggle_no_verify(),
            CommandAction::PushAs(name) => match self.commands.answer_push_name(name) {
                Some(Ok((path, plan))) => self.spawn_command_at(path, vec![plan], None, cx),
                Some(Err(refusal)) => self.refuse_command(refusal, cx),
                None => {}
            },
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
        summary: impl Into<Label>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        push_severity(&self.messages, MessageSeverity::Warning, summary, detail, None, cx);
    }

    pub(super) fn refuse_command(&mut self, refusal: CommandRefusal, cx: &mut Context<Self>) {
        self.warn(refusal.line(), None, cx);
    }

    pub(super) fn report_command_error(
        &mut self,
        summary: impl Into<Caption>,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        let summary: Caption = summary.into();
        self.report_command_failure(summary, None, error, cx);
    }

    fn report_command_failure(
        &mut self,
        summary: impl Into<Caption>,
        remote: Option<&str>,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        let summary: Caption = summary.into();
        if let Some(reason) = command_unavailable(error) {
            self.mark_unavailable(reason, cx);
        }
        if !is_superseded(error) {
            let failure = command_failure(summary, remote, error);
            let view = cx.entity().downgrade();
            let reconnect = failure.sign_in_refused.then(|| {
                ToastAction::new(copy::COMMON_RECONNECT, move |_, cx| {
                    if let Some(view) = view.upgrade() {
                        view.update(cx, |_, cx| cx.emit(RepositoryEvent::OpenAccountSettings));
                    }
                })
            });
            if failure.next_step {
                self.messages.update(cx, |messages, cx| {
                    messages.push_next_step(failure.summary, failure.detail, reconnect, cx)
                });
            } else {
                self.messages.update(cx, |messages, cx| {
                    let CommandFailure { summary, note, detail, .. } = failure;
                    messages.push_noted(summary, note, detail, reconnect, cx)
                });
            }
        }
        cx.notify();
    }

    pub(super) fn spawn_command(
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
        let cancellable = plans.iter().find(|plan| plan.cancellable()).map(|plan| plan.kind);
        let scheduler_job = match cancellable
            .map(|_| named_job_for_scope(PULL_SCHEDULER_JOB, &path))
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
        let pull_job = scheduler_job.clone().zip(cancellable).map(|(scheduler_job, kind)| {
            let canceller = transport_canceller(
                self.runtime.clone(),
                self.messages.clone(),
                scheduler_job,
                kind.cancel_failed(),
            );
            self.jobs.update(cx, |jobs, cx| jobs.start_cancellable(kind.job(), canceller, cx))
        });
        self.commands.pull_job = pull_job.filter(|_| cancellable == Some(CommandKind::Pull));
        let before = self.checked_out_tip(&path);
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
            let mut rebased = false;
            for mut plan in plans {
                let step = TransportStep {
                    runtime: &runtime,
                    path: &path,
                    pull_job,
                    scheduler_job: scheduler_job.as_ref(),
                };
                let (outcome, warning) = match step.aim(&mut plan).await {
                    Ok(None) => step.run(&plan, &jobs, &messages, cx).await,
                    Ok(Some(target)) => {
                        if let Some(view) = this.upgrade() {
                            view.update(cx, |view, cx| view.show_changed_target(&plan, target, cx));
                        }
                        break;
                    }
                    Err(error) => (Err(error), None),
                };
                rebased |= matches!(&outcome, Ok(TransportResult::Pull(pull))
                    if matches!(pull.status, PullStatus::Rebased));
                let stop = (outcome.is_err() && plan.kind != CommandKind::Fetch)
                    || matches!(&outcome, Ok(TransportResult::Pull(pull)) if !matches!(pull.status,
                        PullStatus::UpToDate | PullStatus::FastForwarded | PullStatus::Merged | PullStatus::Rebased));
                let remote_changed = matches!(&outcome, Ok(TransportResult::Pull(pull))
                    if pull.refusal_reason == Some(shared_types::PullRefusalReason::RemoteChanged));
                let pushed = match &outcome {
                    Ok(TransportResult::PushRefspec(push)) => {
                        Some((
                            push.remote_name.clone(),
                            push.remote_oid.clone(),
                            push.branch_name.clone(),
                        ))
                    }
                    Ok(_) | Err(_) => None,
                };
                let outcome = outcome.and_then(|result| plan.report(result));
                if outcome.is_ok()
                    && let Some(pushed) = pushed
                    && let Some(view) = this.upgrade()
                {
                    view.update(cx, |view, cx| view.announce_push(pushed, cx));
                }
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
                view.update(cx, |view, cx| {
                    view.finish_commands(&path, settled, cx);
                    view.announce_branches_above(before.filter(|_| rebased), cx);
                });
            }
        })
        .detach();
    }

    fn announce_push(
        &mut self,
        (remote_name, head_oid, branch): (String, String, String),
        cx: &mut Context<Self>,
    ) {
        if let RepositoryState::Ready(data) = &self.state
            && let Some(common_directory) = data.common_directory.clone()
        {
            let pushed = PushedRef { common_directory, remote_name, head_oid, branch };
            cx.emit(RepositoryEvent::Pushed(pushed));
        }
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
            self.warn(plan.kind.cancelled(), None, cx);
            return plan.kind == CommandKind::Fetch;
        }
        if let Err(error @ Error::RebasedLocalChanges { .. }) = &outcome {
            self.warn(copy::PULL_LEFT_LOCAL_CHANGES, Some(error.to_string()), cx);
            return true;
        }
        if let Some(error) = outcome.as_ref().err().filter(|error| is_outcome_unknown(error)) {
            let job = plan.kind.job();
            let summary = Label::sentence(move || copy::outcome_unknown(job.as_str()));
            self.warn(summary, Some(error.to_string()), cx);
            return true;
        }
        if outcome.as_ref().is_ok_and(|report| report.fetched)
            && let Some(remote) = plan.remote()
            && let RepositoryState::Ready(data) = &self.state
            && let Some(common) = &data.common_directory
        {
            cx.default_global::<FetchHistory>()
                .0
                .entry((common.clone(), remote.to_owned()))
                .or_default()
                .succeed(epoch_seconds(SystemTime::now()));
        }
        match outcome {
            Ok(report) => {
                if plan.kind == CommandKind::Push && path == self.path {
                    self.resume_new_pull_request(plan, cx);
                }
                if plan.kind == CommandKind::Pull {
                    self.commands.record_pull_outcome(plan.branch(), &report);
                }
                self.messages.update(cx, |messages, cx| {
                    messages.push_lines(report.tone, report.summary, &report.details, cx)
                });
                true
            }
            Err(error) => {
                if self.ask_about_lore_server(&error, path, plan, cx) {
                    return false;
                }
                if plan.kind == CommandKind::Push
                    && self.ask_about_lfs_push(
                        &error,
                        path,
                        LfsResend::Command(Box::new(plan.clone())),
                        cx,
                    )
                {
                    return false;
                }
                if path == self.path
                    && plan.kind == CommandKind::Pull
                    && self.integration_blocked(
                        crate::model::SwitchDialogOperation::Pull(
                            Box::new(plan.clone()),
                            matches!(&error, Error::SwitchMutationRefused { context, .. }
                                if context.pull_rebase == Some(true)),
                        ),
                        &error,
                        cx,
                    )
                {
                    return false;
                }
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
                if error.code() == PUSH_NAME_MISMATCH_CODE
                    && let Some(question) = self.push_question(path, plan)
                {
                    if let Err(refusal) = self.commands.ask_push_name(question) {
                        self.refuse_command(refusal, cx);
                    }
                    cx.notify();
                    return false;
                }
                let remote = plan.remote().filter(|_| plan.kind == CommandKind::Fetch);
                self.report_command_failure(plan.kind.failure(&error), remote, &error, cx);
                error.code() == Error::HistoryStillCut.code()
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
    async fn aim(&self, plan: &mut CommandPlan) -> Result<Option<PushRefspecRequest>> {
        if !plan.follows_target() {
            return Ok(None);
        }
        let branch = plan.branch().map(str::to_owned);
        let target = self.runtime.push_target(self.path.to_path_buf(), branch).await?;
        Ok((!plan.aim(target.clone())).then_some(target))
    }

    async fn run(
        &self,
        plan: &CommandPlan,
        jobs: &Entity<BackgroundJobs>,
        messages: &Entity<MessageCentre>,
        cx: &mut AsyncApp,
    ) -> (Result<TransportResult>, Option<String>) {
        let started = match self.pull_job.filter(|_| plan.cancellable()) {
            Some(job) => job,
            None => jobs.update(cx, |jobs, cx| jobs.start(plan.kind.job(), cx)),
        };
        if let Some(name) = repository_name(self.path) {
            describe(jobs, messages, started, name.to_owned(), cx);
        }
        let scheduler_job = match self.scheduler_job.filter(|_| plan.cancellable()) {
            Some(job) => Ok(job.clone()),
            None => {
                let asked = (plan.remote(), plan.branch());
                named_job_for_request(plan.operation.command_name(), self.path, &asked)
            }
        };
        let scheduler_job = match scheduler_job {
            Ok(job) => job,
            Err(error) => {
                settle(jobs, messages, started, JobOutcome::Failed, cx);
                return (Err(error), None);
            }
        };
        let mut transporting = self.runtime.transport(
            self.path.to_path_buf(),
            plan.operation.clone(),
            Some(scheduler_job.clone()),
        );
        let tracked = (jobs, messages, started);
        let settlement =
            reporting_progress(self.runtime, &scheduler_job, tracked, &mut transporting, cx).await;
        let (outcome, warning) = match settlement {
            Ok(settlement) => (settlement.result, settlement.warning),
            Err(error) => (Err(error), None),
        };
        settle(jobs, messages, started, job_outcome(&outcome), cx);
        (outcome, warning)
    }
}

pub(super) async fn reporting_progress<T>(
    runtime: &RepositoryRuntime,
    scheduler_job: &JobId,
    (jobs, messages, started): (&Entity<BackgroundJobs>, &Entity<MessageCentre>, u64),
    working: &mut (impl Future<Output = T> + Unpin),
    cx: &mut AsyncApp,
) -> T {
    loop {
        tokio::select! {
            biased;
            outcome = &mut *working => return outcome,
            () = cx.background_executor().timer(TRANSPORT_PROGRESS_POLL) => {
                let reported = match runtime.job_progress(scheduler_job.clone()).await {
                    Ok(progress) => jobs.update(cx, |jobs, cx| {
                        jobs.report(started, progress.completed_units, progress.total_units, cx)
                    }),
                    Err(Error::JobNotFound { .. }) => continue,
                    Err(error) => Err(error),
                };
                if let Err(error) = reported {
                    deliver_from_task(messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
                    return working.await;
                }
            }
        }
    }
}

pub(super) fn job_outcome(outcome: &Result<TransportResult>) -> JobOutcome {
    match outcome {
        Ok(TransportResult::Pull(pull)) if pull.status == PullStatus::Cancelled => {
            JobOutcome::Cancelled
        }
        Ok(_) => JobOutcome::Finished,
        Err(error) if error.is_job_cancelled() => JobOutcome::Cancelled,
        Err(Error::RebasedLocalChanges { .. }) => JobOutcome::Finished,
        Err(_) => JobOutcome::Failed,
    }
}

impl RepositoryView {
    pub(super) fn report_missing_files(
        &mut self,
        summary: impl Into<Label>,
        contents: MissingContents,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity().downgrade();
        let messages = self.messages.clone();
        let action = ToastAction::new(copy::FETCH_MISSING_FILES, move |_, cx| {
            let contents = contents.clone();
            if view.update(cx, |view, cx| view.fetch_missing_files(contents, cx)).is_err() {
                let messages = messages.clone();
                cx.defer(move |cx| push_note(&messages, copy::RETRY_UNAVAILABLE, None, cx));
            }
        });
        let action = action.tracked(self.jobs.clone(), copy::JOB_FETCHING_MISSING_FILES);
        let missing = Error::ContentNotCloned;
        self.report_operation_error_with_action(summary, &missing, Some(action), cx);
    }

    fn fetch_missing_files(&mut self, contents: MissingContents, cx: &mut Context<Self>) {
        let operation = TransportOperation::FetchMissing { contents };
        let scheduled =
            match named_job_for_request(operation.command_name(), &self.path, &operation) {
                Ok(scheduled) => scheduled,
                Err(error) => {
                    self.report_operation_error(copy::FETCH_MISSING_FAILED, &error, cx);
                    return;
                }
            };
        let canceller = transport_canceller(
            self.runtime.clone(),
            self.messages.clone(),
            scheduled.clone(),
            copy::FETCH_MISSING_CANCEL_FAILED,
        );
        let job = self.jobs.update(cx, |jobs, cx| {
            jobs.start_cancellable(copy::JOB_FETCHING_MISSING_FILES, canceller, cx)
        });
        let fetching = self.runtime.transport(self.path.clone(), operation, Some(scheduled));
        let jobs = self.jobs.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = match fetching.await {
                Ok(settlement) => settlement.result,
                Err(error) => Err(error),
            };
            settle(&jobs, &messages, job, job_outcome(&outcome), cx);
            let applied = this.update(cx, |view, cx| match &outcome {
                Ok(_) => {
                    view.reload_shown_diff(DiffSlot::History, cx);
                    view.retry_blame(cx);
                    view.reload_file_history(cx);
                }
                Err(error) if error.is_job_cancelled() => {}
                Err(error) => {
                    view.report_operation_error(copy::FETCH_MISSING_FAILED, error, cx);
                }
            });
            if applied.is_err()
                && let Err(error) = outcome
            {
                deliver_from_task(
                    &messages,
                    copy::FETCH_MISSING_FAILED,
                    Some(error.to_string()),
                    cx,
                );
            }
        })
        .detach();
    }
}

pub(super) fn transport_canceller(
    runtime: RepositoryRuntime,
    messages: Entity<MessageCentre>,
    scheduler_job: JobId,
    failed: impl Into<Caption>,
) -> JobCanceller {
    let failed: Caption = failed.into();
    Rc::new(move |_, cx: &mut App| {
        let cancelling = runtime.cancel_job(scheduler_job.clone());
        let messages = messages.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            if let Err(error) = cancelling.await {
                deliver_from_task(&messages, failed, Some(error.to_string()), cx);
            }
        })
        .detach();
    })
}
