use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{AnyElement, App, AsyncApp, Context, Entity, WeakEntity};
use shared_errors::Result;
use shared_types::JobId;
use workspace_runtime::code_index::CodeShare;
use workspace_runtime::jobs::named_job_for_scope;

use super::{RepositoryState, RepositoryView, code_meaning_consent_dialog};
use crate::copy;
use crate::jobs::{
    BackgroundJobs, JobCanceller, JobOutcome, discard, failure_outcome, is_cancelled,
    is_superseded, settle,
};
use crate::messages::{MessageCentre, push_failure, push_note};
use crate::model::ConsentAnswer;
use crate::runtime::RepositoryRuntime;
use crate::theme;
use crate::views::bind;

const CODE_INDEX_JOB: &str = "code-index-build";
const LOADING_JOBS: [::texts::Text; 6] = [
    copy::JOB_OPENING_REPOSITORY,
    copy::JOB_LOADING_REPOSITORY,
    copy::JOB_LOADING_HISTORY,
    copy::JOB_LOADING_WORKING,
    copy::JOB_LOADING_WORKING_DIFF,
    copy::JOB_LOADING_DIFF,
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum CodeIndexing {
    #[default]
    Idle,
    Running {
        due: bool,
    },
    Stopped,
}

#[derive(Clone, Default)]
pub(super) struct IndexCancel {
    stopped: Rc<Cell<bool>>,
    slice: Rc<RefCell<Option<JobId>>>,
}

impl IndexCancel {
    fn stop(&self, runtime: &RepositoryRuntime, messages: &Entity<MessageCentre>, cx: &mut App) {
        self.stopped.set(true);
        if let Some(job) = self.slice.take()
            && let Err(error) = runtime.session.cancel_job(job)
        {
            push_failure(messages, copy::CODE_INDEX_FAILED, &error, cx);
        }
    }
}

impl RepositoryView {
    pub(super) fn stop_code_index_on_release(&self, cx: &mut Context<Self>) {
        cx.on_release(|view, cx| view.code_index_cancel.stop(&view.runtime, &view.messages, cx))
            .detach();
    }

    pub(super) fn ask_code_meaning_consent(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.managed_backend() else {
            return;
        };
        if !self.runtime.indexes_code(&self.path) {
            return;
        }
        let asking = backend.code_meaning_consent_question(self.path.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let asked = asking.await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| match asked {
                    Ok(question) => {
                        view.code_consent = question;
                        cx.notify();
                    }
                    Err(error) => {
                        push_failure(&view.messages, copy::CODE_CONSENT_FAILED, &error, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn code_meaning_consent_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let question = self.code_consent.as_ref()?;
        let on_action = bind(&cx.entity(), Self::code_meaning_consent_action);
        Some(code_meaning_consent_dialog(
            question,
            &self.code_consent_focus,
            &on_action,
            ConsentAnswer::Allow,
            ConsentAnswer::NotNow,
        ))
    }

    fn code_meaning_consent_action(&mut self, action: ConsentAnswer, cx: &mut Context<Self>) {
        let question = self.code_consent.take();
        cx.notify();
        let (ConsentAnswer::Allow, Some(question), Some(backend)) =
            (action, question, self.managed_backend())
        else {
            return;
        };
        let saving = backend.set_ai_help_consent(question, true);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let saved = saving.await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| match saved {
                    Ok(()) => {
                        view.refresh_code_index(cx);
                        view.run_file_search(false, cx);
                    }
                    Err(error) => {
                        push_failure(&view.messages, copy::CODE_CONSENT_FAILED, &error, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn refresh_code_index(&mut self, cx: &mut Context<Self>) {
        if !self.runtime.indexes_code(&self.path) {
            return;
        }
        match &mut self.code_indexing {
            CodeIndexing::Stopped => return,
            CodeIndexing::Running { due } => {
                *due = true;
                return;
            }
            CodeIndexing::Idle => {}
        }
        self.code_indexing = CodeIndexing::Running { due: false };
        let cancel = IndexCancel::default();
        self.code_index_cancel = cancel.clone();
        let (runtime, path) = (self.runtime.clone(), self.path.clone());
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                index_when_quiet(&this, &runtime, path, cancel, (&jobs, &messages), cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.finish_code_index(outcome, cx));
            }
        })
        .detach();
    }

    fn finish_code_index(&mut self, outcome: Result<JobOutcome>, cx: &mut Context<Self>) {
        let due = self.code_indexing == CodeIndexing::Running { due: true };
        self.code_indexing = CodeIndexing::Idle;
        match outcome {
            Ok(JobOutcome::Cancelled | JobOutcome::Warning(_)) => {
                self.code_indexing = CodeIndexing::Stopped
            }
            Err(error) if is_superseded(&error) && !due => {}
            Err(error) if is_superseded(&error) => self.refresh_code_index(cx),
            Err(error) if is_cancelled(&error) => self.code_indexing = CodeIndexing::Stopped,
            Err(error) => {
                if matches!(self.state, RepositoryState::Ready(_)) {
                    push_failure(&self.messages, copy::CODE_INDEX_FAILED, &error, cx);
                }
            }
            Ok(_) if due => self.refresh_code_index(cx),
            Ok(_) => {}
        }
        if self.code_search.incomplete() {
            self.run_file_search(false, cx);
        }
    }
}

async fn index_when_quiet(
    view: &WeakEntity<RepositoryView>,
    runtime: &RepositoryRuntime,
    path: PathBuf,
    cancel: IndexCancel,
    (jobs, messages): (&Entity<BackgroundJobs>, &Entity<MessageCentre>),
    cx: &mut AsyncApp,
) -> Result<JobOutcome> {
    wait_for_loads(jobs, &cancel, cx).await;
    if cancel.stopped.get() {
        return Ok(JobOutcome::Cancelled);
    }
    let canceller = canceller(runtime.clone(), cancel.clone(), messages.clone());
    let id = jobs.update(cx, |jobs, cx| {
        jobs.start_routine_cancellable(copy::JOB_INDEXING_CODE, canceller, cx)
    });
    share_code(runtime, &path, &cancel, messages, cx).await;
    let outcome = index_slices(runtime, path.clone(), jobs, id, &cancel, cx).await;
    if matches!(outcome, Ok(JobOutcome::Finished)) {
        share_code(runtime, &path, &cancel, messages, cx).await;
    }
    match &outcome {
        _ if view.upgrade().is_none() => discard(jobs, messages, id, cx),
        Ok(finished) => settle(jobs, messages, id, *finished, cx),
        Err(error) if is_superseded(error) => discard(jobs, messages, id, cx),
        Err(error) => settle(jobs, messages, id, failure_outcome(error), cx),
    }
    outcome
}

async fn share_code(
    runtime: &RepositoryRuntime,
    path: &Path,
    cancel: &IndexCancel,
    messages: &Entity<MessageCentre>,
    cx: &mut AsyncApp,
) {
    if cancel.stopped.get() {
        return;
    }
    let Some(sharing) = runtime.share_code_index(path) else {
        return;
    };
    match sharing.await {
        Ok(CodeShare::BecameFull(_)) => {
            let repository = Some(path.display().to_string());
            cx.update(|cx| push_note(messages, copy::CODE_SHARE_FULL, repository, cx));
        }
        Ok(CodeShare::Off | CodeShare::Unavailable | CodeShare::Shared(_)) => {}
        Err(error) => {
            cx.update(|cx| push_failure(messages, copy::CODE_SHARE_FAILED, &error, cx));
        }
    }
}

async fn index_slices(
    runtime: &RepositoryRuntime,
    path: PathBuf,
    jobs: &Entity<BackgroundJobs>,
    id: u64,
    cancel: &IndexCancel,
    cx: &mut AsyncApp,
) -> Result<JobOutcome> {
    let (mut completed, mut remaining) = (0_u32, u32::MAX);
    loop {
        if cancel.stopped.get() {
            return Ok(JobOutcome::Cancelled);
        }
        let job = named_job_for_scope(CODE_INDEX_JOB, &path)?;
        *cancel.slice.borrow_mut() = Some(job.clone());
        let slice = runtime.build_code_index(path.clone(), job).await?;
        *cancel.slice.borrow_mut() = None;
        completed = completed.saturating_add(slice.indexed).saturating_add(slice.skipped);
        if slice.over_budget {
            return Ok(JobOutcome::Warning(copy::CODE_INDEX_FULL.into()));
        }
        if slice.remaining == 0 || (slice.remaining >= remaining && slice.indexed == 0) {
            return Ok(JobOutcome::Finished);
        }
        remaining = slice.remaining;
        let total = completed.saturating_add(remaining);
        jobs.update(cx, |jobs, cx| jobs.report(id, completed, Some(total), cx))?;
        if loading(jobs, cx) {
            wait_for_loads(jobs, cancel, cx).await;
        }
    }
}

async fn wait_for_loads(jobs: &Entity<BackgroundJobs>, cancel: &IndexCancel, cx: &mut AsyncApp) {
    loop {
        cx.background_executor().timer(theme::CODE_INDEX_QUIET_WAIT).await;
        if cancel.stopped.get() || !loading(jobs, cx) {
            return;
        }
    }
}

fn loading(jobs: &Entity<BackgroundJobs>, cx: &mut AsyncApp) -> bool {
    jobs.update(cx, |jobs, _| jobs.holds_any(&LOADING_JOBS))
}

fn canceller(
    runtime: RepositoryRuntime,
    cancel: IndexCancel,
    messages: Entity<MessageCentre>,
) -> JobCanceller {
    Rc::new(move |_, cx: &mut App| cancel.stop(&runtime, &messages, cx))
}
