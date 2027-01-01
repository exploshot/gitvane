use crate::messages::{MessageSeverity, push_severity};
use crate::views::bind;
use gpui::{AnyElement, AsyncApp, Context, WeakEntity};
use workspace_runtime::jobs::named_job_for_request;

use super::RepositoryView;
use super::commands::{job_outcome, reporting_progress, transport_canceller};
use crate::copy;
use crate::jobs::settle;
use crate::model::{RequestPlan, SubmoduleSubmission, SubtreeFetchPlan};
use crate::organisms::submodule_form_dialog;
use texts::Label;

impl RepositoryView {
    pub(super) fn submodule_form(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.management.submodule_form()?;
        Some(submodule_form_dialog(
            form,
            self.management.drafts(),
            self.management.submodule_address_preview(),
            &self.form_focus.trap,
            &bind(&cx.entity(), Self::management_action),
            &self.draft_edit_handler(cx),
        ))
    }

    pub(super) fn submit_submodule_form(&mut self, cx: &mut Context<Self>) {
        match self.management.submit_submodule_form() {
            Ok(submission) => {
                self.management.clear_drafts();
                match submission {
                    SubmoduleSubmission::Add(plan) => self.spawn_submodule_add(plan, cx),
                    SubmoduleSubmission::Address(plan) => self.spawn_management_plan(plan, cx),
                }
            }
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn spawn_submodule_add(&mut self, plan: SubtreeFetchPlan, cx: &mut Context<Self>) {
        let RequestPlan { request, job, failure } = plan;
        let scheduler_job =
            match named_job_for_request(request.command_name(), &self.path, &request) {
                Ok(scheduler_job) => scheduler_job,
                Err(error) => return self.report_operation_error(failure, &error, cx),
            };
        let canceller = transport_canceller(
            self.runtime.clone(),
            self.messages.clone(),
            scheduler_job.clone(),
            failure,
        );
        let started = self.jobs.update(cx, |jobs, cx| jobs.start_cancellable(job, canceller, cx));
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let mut adding = runtime.transport(self.path.clone(), request, Some(scheduler_job.clone()));
        self.ref_mutations += 1;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let tracked = (&jobs, &messages, started);
            let settlement =
                reporting_progress(&runtime, &scheduler_job, tracked, &mut adding, cx).await;
            let (outcome, warning) = match settlement {
                Ok(settlement) => (settlement.result, settlement.warning),
                Err(error) => (Err(error), None),
            };
            settle(&jobs, &messages, started, job_outcome(&outcome), cx);
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.ref_mutations = view.ref_mutations.saturating_sub(1);
                    match outcome {
                        Ok(_) => {
                            view.announce(Label::sentence(move || copy::job_finished(job)), cx)
                        }
                        Err(error) => view.report_operation_error(failure, &error, cx),
                    }
                    if let Some(warning) = warning {
                        push_severity(
                            &view.messages,
                            MessageSeverity::Warning,
                            warning,
                            None,
                            None,
                            cx,
                        );
                    }
                    view.reload(cx);
                });
            }
        })
        .detach();
    }
}
