use std::path::PathBuf;

use crate::element_ids;
use gpui::{AnyElement, Context};

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::copy;
use crate::model::{Begin, EnvironmentAction, RunEnvironment, refused_commit};
use crate::organisms::{agent_environment_confirmation, agent_environment_panel, agent_pool_panel};
use crate::runtime::RuntimeFuture;
use crate::views::bind;

impl AgentsView {
    pub(super) fn environment_panels(&self, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let handler = bind(&cx.entity(), Self::environment_action);
        [agent_environment_panel(&self.environment, &handler), agent_pool_panel(&self.environment)]
    }

    pub(super) fn environment_confirmation(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        agent_environment_confirmation(
            &self.environment,
            &bind(&cx.entity(), Self::environment_action),
        )
    }

    pub(super) fn review_run_environment(&mut self, cx: &mut Context<Self>) {
        let refused = self.runs.selected_run().and_then(|run| {
            refused_commit(run).map(|commit| (PathBuf::from(&run.repository_id), commit.to_owned()))
        });
        let Some((path, commit)) = refused else {
            return;
        };
        let work = self.runs_backend.environment_approval(path.clone(), commit.clone());
        let job = RunsJob::new(
            Some(copy::JOB_LOADING_AGENT_ENV.as_str()),
            copy::AGENT_ENV_LOAD_FAILED.as_str(),
            element_ids::AGENT_ENV_LOAD_GROUP,
        );
        self.runs_job(
            job,
            work,
            |view, approval, cx| {
                if !view.environment.ask_for_run(RunEnvironment { path, commit, approval }) {
                    view.warn(copy::AGENT_ENV_ALREADY_APPROVED.to_owned(), cx);
                }
            },
            cx,
        );
    }

    pub(super) fn sync_environment(&mut self, cx: &mut Context<Self>) {
        if self.environment.environment_idle() {
            self.load_environment(cx);
        }
        self.load_pool(cx);
    }

    fn load_environment(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.repository.clone() else {
            return;
        };
        if self.environment.environment.start() == Begin::Deferred {
            return;
        }
        let work = self.runs_backend.environment(path);
        let job = RunsJob::new(
            Some(copy::JOB_LOADING_AGENT_ENV.as_str()),
            copy::AGENT_ENV_LOAD_FAILED.as_str(),
            element_ids::AGENT_ENV_LOAD_GROUP,
        )
        .failing(|view| view.environment.environment.abort());
        self.runs_job(job, work, |view, loaded, _| view.environment.environment.finish(loaded), cx);
    }

    fn load_pool(&mut self, cx: &mut Context<Self>) {
        if self.environment.pool.start() == Begin::Deferred {
            return;
        }
        let work = self.runs_backend.pool();
        let job = RunsJob::new(
            Some(copy::JOB_LOADING_AGENT_POOL.as_str()),
            copy::AGENT_POOL_LOAD_FAILED.as_str(),
            element_ids::AGENT_POOL_LOAD_GROUP,
        )
        .failing(|view| view.environment.pool.abort());
        self.runs_job(
            job,
            work,
            |view, (registry, concurrency), _| view.environment.apply_pool(&registry, concurrency),
            cx,
        );
    }

    fn mutate_environment<T: 'static>(
        &mut self,
        label: &'static str,
        work: RuntimeFuture<T>,
        cx: &mut Context<Self>,
    ) {
        self.environment.set_busy(true);
        let job = RunsJob::new(
            Some(label),
            copy::AGENT_ENV_ACTION_FAILED.as_str(),
            element_ids::AGENT_ENV_ACTION_GROUP,
        )
        .failing(|view| view.environment.set_busy(false));
        self.runs_job(
            job,
            work,
            |view, _, cx| {
                view.environment.set_busy(false);
                view.load_environment(cx);
            },
            cx,
        );
    }

    fn environment_action(&mut self, action: EnvironmentAction, cx: &mut Context<Self>) {
        if self.environment.busy() {
            return;
        }
        match action {
            EnvironmentAction::Refresh => self.load_environment(cx),
            EnvironmentAction::Rebuild => {
                if let Some(path) = self.repository.clone() {
                    let work = self.runs_backend.rebuild_environment(path);
                    self.mutate_environment(copy::JOB_REBUILDING_AGENT_ENV.as_str(), work, cx);
                }
            }
            EnvironmentAction::Prune => {
                let work = self.runs_backend.prune_environment();
                self.mutate_environment(copy::JOB_PRUNING_AGENT_ENV.as_str(), work, cx);
            }
            EnvironmentAction::RequestApproval => self.environment.request_approval(),
            EnvironmentAction::DismissApproval => self.environment.dismiss_approval(),
            EnvironmentAction::ConfirmApproval => {
                let digest = self
                    .environment
                    .pending_approval()
                    .map(|(confirmation, _)| confirmation.subject);
                let target = match self.environment.take_run() {
                    Some(run) => Some((run.path, Some(run.commit))),
                    None => self.repository.clone().map(|path| (path, None)),
                };
                self.environment.dismiss_approval();
                if let (Some((path, commit)), Some(digest)) = (target, digest) {
                    let work = self.runs_backend.approve_hosts(path, commit, digest);
                    self.mutate_environment(copy::JOB_APPROVING_AGENT_HOSTS.as_str(), work, cx);
                }
            }
        }
        cx.notify();
    }
}
