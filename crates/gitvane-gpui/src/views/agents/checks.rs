use crate::element_ids;
use gpui::{AnyElement, Context};
use shared_types::LocalCheckDefinition;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::atoms::ActionHandler;
use crate::copy;
use crate::jobs::JobTracking;
use crate::model::{ChecksAction, ChecksForm};
use crate::organisms::{checks_modal, checks_setup_row};
use crate::runtime::{RuntimeFuture, is_remote_path};
use crate::views::bind;

impl AgentsView {
    pub(super) fn open_checks(&mut self, repository: String, cx: &mut Context<Self>) {
        let work = self.runs_backend.local_checks(repository.clone());
        self.checks = Some(ChecksForm::new(repository));
        self.checks_job(copy::JOB_LOADING_CHECKS.as_str(), work, |_| {}, cx);
    }

    fn checks_action(&mut self, action: ChecksAction, cx: &mut Context<Self>) {
        let Some(form) = self.checks.as_mut() else {
            return;
        };
        match action {
            ChecksAction::Type(field, text) => form.type_text(field, text),
            ChecksAction::Close => self.checks = None,
            ChecksAction::Save => {
                let ready = form.definition().filter(|_| !form.pending);
                if let Some(definition) = ready {
                    let repository = form.repository.clone();
                    form.pending = true;
                    let work = self.runs_backend.save_local_check(repository, definition);
                    self.checks_job(copy::JOB_SAVING_CHECK.as_str(), work, ChecksForm::saved, cx);
                }
            }
            ChecksAction::Remove(name) if !form.pending => {
                let repository = form.repository.clone();
                form.pending = true;
                let work = self.runs_backend.remove_local_check(repository, name);
                self.checks_job(copy::JOB_REMOVING_CHECK.as_str(), work, |_| {}, cx);
            }
            ChecksAction::Remove(_) => {}
        }
        cx.notify();
    }

    fn checks_job(
        &mut self,
        label: &'static str,
        work: RuntimeFuture<Vec<LocalCheckDefinition>>,
        done: fn(&mut ChecksForm),
        cx: &mut Context<Self>,
    ) {
        let Some(repository) = self.checks.as_ref().map(|form| form.repository.clone()) else {
            return;
        };
        let job =
            RunsJob::new(Some(label), copy::CHECKS_FAILED.as_str(), element_ids::CHECKS_GROUP);
        let settle = |view: &mut Self| {
            view.checks.iter_mut().for_each(|form| form.pending = false);
        };
        self.runs_job_settling(
            job,
            JobTracking::finished(),
            work,
            settle,
            move |view, checks, _| {
                let shown = view.checks.iter_mut().filter(|form| form.repository == repository);
                shown.for_each(|form| {
                    done(form);
                    form.checks = Some(checks.clone());
                });
            },
            cx,
        );
    }

    pub(super) fn checks_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let remote = self.repository.as_deref().is_some_and(is_remote_path);
        checks_setup_row(remote, &bind(&cx.entity(), Self::run_action))
    }

    pub(super) fn checks_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.checks.as_ref()?;
        let on_action: ActionHandler<ChecksAction> = bind(&cx.entity(), Self::checks_action);
        Some(checks_modal(form, &self.checks_focus.trap, &on_action))
    }
}
