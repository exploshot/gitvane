use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::remote_workers::{
    RemoteWorkerLaunch, RemoteWorkerOutputEvent, RemoteWorkerProfile,
};
use gpui::prelude::*;
use gpui::{AnyElement, AsyncApp, Context, Div, WeakEntity, div};
use shared_errors::{Error, Result};
use shared_types::remote_consent::ResourceBundleStatus;
use shared_types::remote_workers::MAX_WORKER_TASK_INPUT_BYTES;
use shared_types::{RepositoryEndpoint, parse_repository_endpoint};

use super::RepositoryView;
use super::operations::push_note;
use crate::atoms::dialog_panel;
use crate::copy;
use crate::jobs::{JobOutcome, track};
use crate::model::{RemoteWorkersModel, SessionKey};
use crate::organisms::{
    WorkerAction, WorkerHandler, WorkerPanel, remote_worker_panel, scrim_modal,
};
use crate::remote::{RemoteRuntime, WorkerOutput};
use crate::theme;
use crate::worker_reports::{
    report_acknowledge_failure, report_bundle_status, report_profiles_failure,
};

pub(super) struct WorkersState {
    model: RemoteWorkersModel,
    session: Option<SessionKey>,
    input: String,
    profile_menu_open: bool,
    truncation_reported: Option<String>,
    blocked: bool,
    bundle: ResourceBundleStatus,
    open: bool,
    job: Option<u64>,
}

impl WorkersState {
    pub(super) fn new() -> Self {
        Self {
            model: RemoteWorkersModel::default(),
            session: None,
            input: String::new(),
            profile_menu_open: false,
            truncation_reported: None,
            blocked: false,
            bundle: ResourceBundleStatus::Unknown,
            open: false,
            job: None,
        }
    }
}

pub(super) fn remote_endpoint(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    matches!(parse_repository_endpoint(text), Ok(RepositoryEndpoint::Remote { .. }))
        .then(|| text.to_owned())
}

impl RepositoryView {
    fn worker_endpoint(&self) -> Option<String> {
        remote_endpoint(&self.path)
    }

    fn report_worker_error(&self, summary: &'static str, error: &Error, cx: &mut Context<Self>) {
        push_note(&self.messages, summary, Some(error.to_string()), cx);
    }

    pub fn open_workers(&mut self, cx: &mut Context<Self>) {
        if self.worker_endpoint().is_none() {
            push_note(&self.messages, copy::WORKER_NOT_REMOTE, None, cx);
            return;
        }
        self.workers.open = true;
        cx.notify();
    }

    pub(super) fn close_workers(&mut self) -> bool {
        std::mem::take(&mut self.workers.open)
    }

    fn finish_worker_job(&mut self, outcome: JobOutcome, cx: &mut Context<Self>) {
        let Some(job) = self.workers.job.take() else { return };
        let finished = self.jobs.update(cx, |jobs, cx| jobs.finish(job, outcome, cx));
        if let Err(error) = finished {
            push_note(&self.messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
        }
    }

    fn settle_worker_job(&mut self, endpoint: &str, cx: &mut Context<Self>) {
        let Some(run) = self.workers.model.run(endpoint).filter(|run| run.outcome.is_some()) else {
            return;
        };
        let outcome = if run.succeeded() { JobOutcome::Finished } else { JobOutcome::Failed };
        self.finish_worker_job(outcome, cx);
    }

    pub(super) fn load_workers(&mut self, cx: &mut Context<Self>) {
        let (Some(endpoint), Some(remote)) =
            (self.worker_endpoint(), self.runtime.remote().cloned())
        else {
            return;
        };
        match self.connect_workers(&remote, &endpoint) {
            Ok((key, output)) => {
                self.workers.model.subscription_ready();
                if let Err(refusal) = self.workers.model.begin_profiles(&endpoint, key.clone()) {
                    push_note(&self.messages, refusal.line(), None, cx);
                    return;
                }
                self.release_worker_output_on_drop(&remote, &endpoint, output.subscription.id, cx);
                self.spawn_worker_profiles(&remote, &endpoint, &key, cx);
                self.spawn_worker_output(remote.clone(), endpoint.clone(), key, output, cx);
                self.refresh_worker_blocked(&remote, &endpoint, cx);
            }
            Err(error) => self.report_worker_error(copy::WORKER_CONNECT_FAILED, &error, cx),
        }
    }

    fn release_worker_output_on_drop(
        &self,
        remote: &Arc<RemoteRuntime>,
        endpoint: &str,
        subscription: u64,
        cx: &mut Context<Self>,
    ) {
        let (remote, endpoint, messages) =
            (Arc::clone(remote), endpoint.to_owned(), self.messages.clone());
        cx.on_release(move |_, cx| {
            if let Err(error) = remote.release_worker_output(&endpoint, subscription) {
                push_note(&messages, copy::WORKER_RELEASE_FAILED, Some(error.to_string()), cx);
            }
        })
        .detach();
    }

    fn connect_workers(
        &mut self,
        remote: &RemoteRuntime,
        endpoint: &str,
    ) -> Result<(SessionKey, WorkerOutput)> {
        let origin = remote.worker_origin(endpoint)?;
        let output = remote.subscribe_worker_output(endpoint)?;
        self.workers.bundle = remote.resource_bundle_status(endpoint)?;
        let key = SessionKey { session_id: origin.session_id, incarnation: origin.incarnation };
        self.workers.session = Some(key.clone());
        Ok((key, output))
    }

    fn spawn_worker_profiles(
        &self,
        remote: &RemoteRuntime,
        endpoint: &str,
        key: &SessionKey,
        cx: &mut Context<Self>,
    ) {
        let loading = remote.worker_profiles(endpoint);
        let (endpoint, key) = (endpoint.to_owned(), key.clone());
        let (messages, jobs) = (self.messages.clone(), self.jobs.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_LOADING_WORKER_PROFILES, loading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.apply_worker_profiles(&endpoint, &key, outcome, cx)
                });
            }
        })
        .detach();
    }

    fn apply_worker_profiles(
        &mut self,
        endpoint: &str,
        key: &SessionKey,
        outcome: Result<Vec<RemoteWorkerProfile>>,
        cx: &mut Context<Self>,
    ) {
        let result = outcome.map_err(|error| error.to_string());
        let failure = result.as_ref().err().cloned();
        self.workers.model.finish_profiles(endpoint, key, result);
        if let Some(detail) = failure {
            self.messages.update(cx, |messages, cx| {
                report_profiles_failure(messages, endpoint, &detail, cx)
            });
        }
        cx.notify();
    }

    fn spawn_worker_output(
        &self,
        remote: Arc<RemoteRuntime>,
        endpoint: String,
        key: SessionKey,
        output: WorkerOutput,
        cx: &mut Context<Self>,
    ) {
        let WorkerOutput { subscription, mut events } = output;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut delivered = 0u64;
            while let Some(event) = events.recv().await {
                delivered += 1;
                let Some(view) = this.upgrade() else { return };
                view.update(cx, |view, cx| {
                    let acknowledged =
                        remote.acknowledge_worker_output(&endpoint, subscription.id, delivered);
                    view.apply_worker_event(&remote, &endpoint, &key, &event, acknowledged, cx)
                });
            }
            let ended = remote.worker_output_ended(&endpoint);
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.workers.model.retire();
                    view.finish_worker_job(JobOutcome::Failed, cx);
                    view.report_worker_ended(ended, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn report_worker_ended(&self, ended: Result<Option<String>>, cx: &mut Context<Self>) {
        let detail = match ended {
            Ok(detail) => detail,
            Err(error) => Some(error.to_string()),
        };
        push_note(&self.messages, copy::WORKER_INTERRUPTED, detail, cx);
    }

    fn apply_worker_event(
        &mut self,
        remote: &RemoteRuntime,
        endpoint: &str,
        key: &SessionKey,
        event: &RemoteWorkerOutputEvent,
        acknowledged: Result<()>,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = acknowledged {
            let detail = error.to_string();
            self.messages.update(cx, |messages, cx| {
                report_acknowledge_failure(messages, endpoint, &detail, cx)
            });
        }
        if self.workers.model.receive(event, key) {
            let finished =
                self.workers.model.run(endpoint).is_some_and(|run| run.outcome.is_some());
            if finished {
                self.settle_worker_job(endpoint, cx);
                self.refresh_worker_blocked(remote, endpoint, cx);
            }
            self.report_truncation(endpoint, cx);
            cx.notify();
        }
    }

    fn report_truncation(&mut self, endpoint: &str, cx: &mut Context<Self>) {
        let Some(lease_id) = self
            .workers
            .model
            .run(endpoint)
            .filter(|run| run.truncated)
            .map(|run| run.lease_id.clone())
        else {
            return;
        };
        if self.workers.truncation_reported.as_ref() != Some(&lease_id) {
            self.workers.truncation_reported = Some(lease_id);
            self.warn(copy::WORKER_TRUNCATED, None, cx);
        }
    }

    fn refresh_worker_blocked(
        &self,
        remote: &RemoteRuntime,
        endpoint: &str,
        cx: &mut Context<Self>,
    ) {
        let checking = remote.worker_blocked(endpoint);
        let (messages, jobs) = (self.messages.clone(), self.jobs.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_CHECKING_WORKER_LEASES, checking, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(blocked) => view.workers.blocked = blocked,
                        Err(error) => {
                            view.workers.blocked = true;
                            view.report_worker_error(copy::WORKER_LEASES_FAILED, &error, cx);
                        }
                    }
                    if view.workers.blocked {
                        view.workers.profile_menu_open = false;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn worker_action(&mut self, action: WorkerAction, cx: &mut Context<Self>) {
        let Some(endpoint) = self.worker_endpoint() else { return };
        let editable = !self.workers.model.pending(&endpoint) && !self.workers.blocked;
        match action {
            WorkerAction::ProfileMenu(open) => self.workers.profile_menu_open = open && editable,
            WorkerAction::PickProfile(index) if editable => {
                self.workers.profile_menu_open = false;
                if let Err(refusal) = self.workers.model.select_profile(&endpoint, index) {
                    push_note(&self.messages, refusal.line(), None, cx);
                }
            }
            WorkerAction::PickProfile(_) => self.workers.profile_menu_open = false,
            WorkerAction::Type(text) => {
                if text.len() <= MAX_WORKER_TASK_INPUT_BYTES {
                    self.workers.input = text;
                } else {
                    push_note(&self.messages, copy::WORKER_INPUT_INVALID, None, cx);
                }
            }
            WorkerAction::Launch => {
                self.workers.profile_menu_open = false;
                self.launch_worker(&endpoint, cx);
            }
        }
        cx.notify();
    }

    fn launch_worker(&mut self, endpoint: &str, cx: &mut Context<Self>) {
        let (Some(remote), Some(key)) =
            (self.runtime.remote().cloned(), self.workers.session.clone())
        else {
            return;
        };
        let Some(profile_id) =
            self.workers.model.selected_profile(endpoint).map(|profile| profile.profile_id.clone())
        else {
            return;
        };
        let bundle = self.workers.bundle;
        if matches!(
            bundle,
            ResourceBundleStatus::Unknown | ResourceBundleStatus::FailedVerification
        ) {
            self.messages
                .update(cx, |messages, cx| report_bundle_status(messages, endpoint, bundle, cx));
            return;
        }
        let input = self.workers.input.clone();
        if let Err(refusal) = self.workers.model.begin_launch(endpoint, &key, &profile_id, &input) {
            push_note(&self.messages, refusal.line(), None, cx);
            return;
        }
        let launching = remote.launch_worker(endpoint, profile_id.clone(), input);
        let endpoint = endpoint.to_owned();
        let (messages, jobs) = (self.messages.clone(), self.jobs.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LAUNCHING_WORKER, launching, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.apply_worker_launch(&remote, &endpoint, &key, &profile_id, outcome, cx)
                });
            }
        })
        .detach();
    }

    fn apply_worker_launch(
        &mut self,
        remote: &RemoteRuntime,
        endpoint: &str,
        key: &SessionKey,
        profile_id: &str,
        outcome: Result<RemoteWorkerLaunch>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(launch) => {
                match self.workers.model.complete_launch(endpoint, key, profile_id, launch) {
                    Ok(()) => {
                        self.workers.input.clear();
                        let job = self
                            .jobs
                            .update(cx, |jobs, cx| jobs.start(copy::JOB_RUNNING_WORKER, cx));
                        self.workers.job = Some(job);
                        self.settle_worker_job(endpoint, cx);
                    }
                    Err(line) => push_note(&self.messages, line, None, cx),
                }
                self.refresh_worker_blocked(remote, endpoint, cx);
            }
            Err(error) => {
                self.workers.model.abort_launch(endpoint);
                self.report_worker_error(copy::WORKER_LAUNCH_FAILED, &error, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn workers_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.workers_panel(cx).filter(|_| self.workers.open)?;
        Some(scrim_modal(dialog_panel(theme::palette().border).child(panel)))
    }

    fn workers_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        let endpoint = self.worker_endpoint()?;
        let entity = cx.entity();
        let on_action: WorkerHandler =
            Rc::new(move |action, cx| entity.update(cx, |view, cx| view.worker_action(action, cx)));
        let model = &self.workers.model;
        let profiles = model.profiles(&endpoint)?;
        let selected = model.selected_profile(&endpoint).map(|profile| profile.profile_id.as_str());
        let panel = WorkerPanel {
            profiles,
            selected,
            menu_open: self.workers.profile_menu_open,
            input: &self.workers.input,
            loading: model.profiles_loading(&endpoint),
            load_failed: model.profiles_error(&endpoint).is_some(),
            pending: model.pending(&endpoint),
            blocked: self.workers.blocked,
            launchable: model.can_launch(
                &endpoint,
                ResourceBundleStatus::Available,
                self.workers.blocked,
                selected,
                &self.workers.input,
            ),
            run: model.run(&endpoint),
        };
        Some(div().child(remote_worker_panel(&panel, &on_action)))
    }
}
