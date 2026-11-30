use std::rc::Rc;

use gpui::{AnyElement, Context};

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::atoms::ActionHandler;
use crate::copy;
use crate::model::{DETAIL_TAB_ENVIRONMENT, DETAIL_TAB_POOL, EnvironmentAction};
use crate::organisms::{
    DetailPanel, agent_environment_confirmation, agent_environment_panel, agent_pool_panel,
};
use crate::runtime::RuntimeFuture;

impl AgentsView {
    fn environment_handler(&self, cx: &mut Context<Self>) -> ActionHandler<EnvironmentAction> {
        let entity = cx.entity();
        Rc::new(move |action, cx| entity.update(cx, |view, cx| view.environment_action(action, cx)))
    }

    pub(super) fn environment_panels(&self, cx: &mut Context<Self>) -> Vec<DetailPanel> {
        let handler = self.environment_handler(cx);
        vec![
            DetailPanel {
                id: DETAIL_TAB_ENVIRONMENT,
                label: copy::AGENT_DETAIL_ENVIRONMENT,
                body: agent_environment_panel(&self.environment, &handler),
            },
            DetailPanel {
                id: DETAIL_TAB_POOL,
                label: copy::AGENT_DETAIL_POOL,
                body: agent_pool_panel(&self.environment),
            },
        ]
    }

    pub(super) fn environment_confirmation(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        agent_environment_confirmation(&self.environment, &self.environment_handler(cx))
    }

    pub(super) fn sync_environment(&mut self, cx: &mut Context<Self>) {
        let tab = self.runs.detail_tab();
        if tab == DETAIL_TAB_ENVIRONMENT && self.environment.environment_idle() {
            self.load_environment(cx);
        }
        if tab == DETAIL_TAB_POOL {
            self.load_pool(cx);
        }
    }

    fn load_environment(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.repository.clone() else {
            return;
        };
        if !self.environment.begin_environment() {
            return;
        }
        let work = self.runs_backend.environment(path);
        let job = RunsJob::new(
            Some(copy::JOB_LOADING_AGENT_ENV),
            copy::AGENT_ENV_LOAD_FAILED,
            copy::AGENT_ENV_LOAD_GROUP,
        )
        .failing(|view| view.environment.fail_environment());
        self.runs_job(
            job,
            work,
            |view, (status, approval), _| view.environment.apply_environment(status, approval),
            cx,
        );
    }

    fn load_pool(&mut self, cx: &mut Context<Self>) {
        if !self.environment.begin_pool() {
            return;
        }
        let work = self.runs_backend.pool();
        let job = RunsJob::new(
            Some(copy::JOB_LOADING_AGENT_POOL),
            copy::AGENT_POOL_LOAD_FAILED,
            copy::AGENT_POOL_LOAD_GROUP,
        )
        .failing(|view| view.environment.fail_pool());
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
        let job =
            RunsJob::new(Some(label), copy::AGENT_ENV_ACTION_FAILED, copy::AGENT_ENV_ACTION_GROUP)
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
                    self.mutate_environment(copy::JOB_REBUILDING_AGENT_ENV, work, cx);
                }
            }
            EnvironmentAction::Prune => {
                let work = self.runs_backend.prune_environment();
                self.mutate_environment(copy::JOB_PRUNING_AGENT_ENV, work, cx);
            }
            EnvironmentAction::RequestApproval => self.environment.request_approval(),
            EnvironmentAction::DismissApproval => self.environment.dismiss_approval(),
            EnvironmentAction::ConfirmApproval => {
                let digest = self.environment.approval_digest();
                self.environment.dismiss_approval();
                if let (Some(path), Some(digest)) = (self.repository.clone(), digest) {
                    let work = self.runs_backend.approve_hosts(path, digest);
                    self.mutate_environment(copy::JOB_APPROVING_AGENT_HOSTS, work, cx);
                }
            }
        }
        cx.notify();
    }
}
