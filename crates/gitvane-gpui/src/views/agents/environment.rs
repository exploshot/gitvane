use std::rc::Rc;

use gpui::{AnyElement, AsyncApp, Context, WeakEntity};

use super::{AgentsView, report_to};
use crate::atoms::ActionHandler;
use crate::copy;
use crate::jobs::track;
use crate::messages::MessageKind;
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

    pub(super) fn reset_environment(&mut self, cx: &mut Context<Self>) {
        self.environment.reset(self.repository.is_some());
        self.sync_environment(cx);
    }

    pub(super) fn sync_environment(&mut self, cx: &mut Context<Self>) {
        let tab = self.runs.detail_tab();
        if tab == DETAIL_TAB_ENVIRONMENT && self.environment.environment_idle() {
            self.load_environment(cx);
        }
        if tab == DETAIL_TAB_POOL && self.environment.pool_idle() {
            self.load_pool(cx);
        }
    }

    fn environment_job<T: 'static>(
        &mut self,
        label: &'static str,
        failure: (&'static str, &'static str),
        work: RuntimeFuture<T>,
        settle: impl FnOnce(&mut Self, Option<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (group, summary) = failure;
        let (jobs, messages, epoch) = (self.jobs.clone(), self.messages.clone(), self.epoch);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, label, work, cx).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                if view.epoch == epoch {
                    match outcome {
                        Ok(value) => {
                            view.messages
                                .update(cx, |messages, cx| messages.dismiss_group(group, cx));
                            settle(view, Some(value), cx);
                        }
                        Err(error) => {
                            report_to(
                                &view.messages,
                                group,
                                MessageKind::AgentRunFailed,
                                None,
                                summary,
                                error.to_string(),
                                cx,
                            );
                            settle(view, None, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_environment(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.repository.clone() else {
            return;
        };
        self.environment.begin_environment();
        let work = self.runs_backend.environment(path);
        self.environment_job(
            copy::JOB_LOADING_AGENT_ENV,
            (copy::AGENT_ENV_LOAD_GROUP, copy::AGENT_ENV_LOAD_FAILED),
            work,
            |view, outcome, _| match outcome {
                Some((status, approval)) => view.environment.apply_environment(status, approval),
                None => view.environment.fail_environment(),
            },
            cx,
        );
    }

    fn load_pool(&mut self, cx: &mut Context<Self>) {
        self.environment.begin_pool();
        let work = self.runs_backend.pool();
        self.environment_job(
            copy::JOB_LOADING_AGENT_POOL,
            (copy::AGENT_POOL_LOAD_GROUP, copy::AGENT_POOL_LOAD_FAILED),
            work,
            |view, outcome, _| match outcome {
                Some(registry) => view.environment.apply_pool(&registry),
                None => view.environment.fail_pool(),
            },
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
        self.environment_job(
            label,
            (copy::AGENT_ENV_ACTION_GROUP, copy::AGENT_ENV_ACTION_FAILED),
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
