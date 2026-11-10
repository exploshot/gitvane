use std::rc::Rc;
use std::time::Duration;

use gitvane_core::model_providers::{ModelProviderLoginPhase, ModelProviderLoginStatus};
use gpui::{AsyncApp, ClipboardItem, Context, Div, KeyDownEvent, WeakEntity};
use shared_errors::Error;
use shared_types::account_registry::AccountToolKind;

use super::{SettingsView, report_to};
use crate::atoms::{ActionHandler, edited_text};
use crate::copy;
use crate::element_ids::{KEY_ENTER, KEY_ESCAPE, KEY_TAB};
use crate::jobs::{JobOutcome, track};
use crate::messages::MessageKind;
use crate::model::{
    ManagedCommand, ManagedPage, ManagedRow, ManagedState, ModelForm, ModelFormAction,
};
use crate::organisms::model_provider_form;
use crate::runtime::RuntimeFuture;

const REFRESH_INTERVAL: Duration = Duration::from_secs(copy::MODEL_REFRESH_SECONDS);
const LOGIN_POLL_INTERVAL: Duration = Duration::from_millis(copy::MODEL_LOGIN_POLL_MILLIS);

#[derive(Default)]
pub(super) struct ModelProvidersState {
    form: ModelForm,
    generation: u64,
}

impl ModelProvidersState {
    pub(super) fn unfocus(&mut self) {
        self.form.focus(None);
    }
}

impl SettingsView {
    pub(super) fn model_providers_section(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let on_action: ActionHandler<ModelFormAction> = Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| view.model_form_action(action, cx))
        });
        model_provider_form(&self.models.form, &on_action)
    }

    pub fn model_form_action(&mut self, action: ModelFormAction, cx: &mut Context<Self>) {
        let form = &mut self.models.form;
        match action {
            ModelFormAction::Toggle => form.toggle(),
            ModelFormAction::Focus(field) => form.focus(Some(field)),
            ModelFormAction::CycleLane => form.cycle_lane(),
            ModelFormAction::CycleTool => form.cycle_tool(),
            ModelFormAction::FewerRuns => form.fewer_runs(),
            ModelFormAction::MoreRuns => form.more_runs(),
            ModelFormAction::Submit => self.submit_model_form(cx),
            ModelFormAction::Cancel => form.close(),
        }
        cx.notify();
    }

    pub(super) fn model_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(field) = self.models.form.focused() else {
            return false;
        };
        match event.keystroke.key.as_str() {
            KEY_ENTER => self.submit_model_form(cx),
            KEY_TAB => self.models.form.focus_next(),
            KEY_ESCAPE => self.models.form.focus(None),
            _ => {
                if let Some(edited) =
                    edited_text(self.models.form.text(field), &event.keystroke, false)
                {
                    self.models.form.set_text(field, edited);
                }
            }
        }
        cx.notify();
        true
    }

    fn submit_model_form(&mut self, cx: &mut Context<Self>) {
        match self.models.form.submit() {
            Ok(command) => {
                self.messages
                    .update(cx, |messages, cx| messages.dismiss_group(copy::MODEL_FORM_GROUP, cx));
                self.models.form.close();
                self.run_managed(command, cx);
            }
            Err(refusal) => report_to(
                &self.messages,
                copy::MODEL_FORM_GROUP,
                MessageKind::SettingsFailed,
                Some(refusal.detail()),
                refusal.summary(),
                refusal.detail(),
                cx,
            ),
        }
    }

    pub(super) fn run_model_view_command(
        &mut self,
        command: &ManagedCommand,
        cx: &mut Context<Self>,
    ) -> bool {
        match command {
            ManagedCommand::BeginRenameModel { account, label, revision } => {
                self.models.form.open_rename(account.clone(), label.clone(), revision.clone());
            }
            ManagedCommand::CopyText(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
            }
            ManagedCommand::ConnectModel(tool) => self.begin_model_login(*tool, None, cx),
            ManagedCommand::SignInModel { account, tool } => {
                self.begin_model_login(*tool, Some(account.clone()), cx)
            }
            ManagedCommand::CancelModelLogin(account) => {
                self.cancel_model_login(account.clone(), cx)
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn report_model_login(&self, summary: &'static str, detail: String, cx: &mut Context<Self>) {
        report_to(
            &self.messages,
            copy::MODEL_LOGIN_GROUP,
            MessageKind::SettingsFailed,
            Some(summary.to_owned()),
            summary,
            detail,
            cx,
        );
    }

    fn finish_model_job(&self, job: u64, outcome: JobOutcome, cx: &mut Context<Self>) {
        if let Err(error) = self.jobs.update(cx, |jobs, cx| jobs.finish(job, outcome, cx)) {
            self.report_model_login(copy::JOB_UNTRACKED, error.to_string(), cx);
        }
    }

    fn reload_models(&mut self, cx: &mut Context<Self>) {
        if self.managed_page() == Some(ManagedPage::ModelProviders) {
            self.load_managed(ManagedPage::ModelProviders, cx);
        }
    }

    fn begin_model_login(
        &mut self,
        tool: AccountToolKind,
        existing: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let job = self.jobs.update(cx, |jobs, cx| jobs.start(copy::JOB_MODEL_SIGNING_IN, cx));
        let beginning = backend.model_login_begin(tool, existing);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut next = match beginning.await {
                Ok(status) => Some(status),
                Err(error) => {
                    Self::fail_model_login(&this, job, copy::MODEL_LOGIN_FAILED, error, cx);
                    return;
                }
            };
            let mut shown = None;
            while let Some(status) = next {
                let Some(view) = this.upgrade() else {
                    return;
                };
                let account = status.account_id.clone();
                let changed = shown != Some((status.phase, status.terminal_fallback));
                shown = Some((status.phase, status.terminal_fallback));
                let polling =
                    view.update(cx, |view, cx| view.model_login_progress(job, status, changed, cx));
                let (true, Some(account)) = (polling, account) else {
                    return;
                };
                cx.background_executor().timer(LOGIN_POLL_INTERVAL).await;
                next = match backend.model_login_poll(account).await {
                    Ok(status) => Some(status),
                    Err(error) => {
                        Self::fail_model_login(
                            &this,
                            job,
                            copy::MODEL_LOGIN_POLL_FAILED,
                            error,
                            cx,
                        );
                        return;
                    }
                };
            }
        })
        .detach();
    }

    fn model_login_progress(
        &mut self,
        job: u64,
        status: ModelProviderLoginStatus,
        changed: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let running = status.phase == ModelProviderLoginPhase::Running;
        match status.phase {
            ModelProviderLoginPhase::Running => {}
            ModelProviderLoginPhase::SignedIn => {
                self.finish_model_job(job, JobOutcome::Finished, cx);
                self.messages
                    .update(cx, |messages, cx| messages.dismiss_group(copy::MODEL_LOGIN_GROUP, cx));
            }
            ModelProviderLoginPhase::Cancelled => {
                self.finish_model_job(job, JobOutcome::Cancelled, cx)
            }
            ModelProviderLoginPhase::Failed => {
                self.finish_model_job(job, JobOutcome::Failed, cx);
                self.report_model_login(
                    copy::MODEL_LOGIN_FAILED,
                    Error::ModelProviderLoginFailed.to_string(),
                    cx,
                );
            }
            ModelProviderLoginPhase::Unavailable => {
                self.finish_model_job(job, JobOutcome::Failed, cx);
                self.report_model_login(
                    copy::MODEL_LOGIN_UNAVAILABLE,
                    Error::ModelProviderLoginUnavailable.to_string(),
                    cx,
                );
            }
        }
        if changed || !running {
            self.reload_models(cx);
        }
        running
    }

    fn fail_model_login(
        this: &WeakEntity<Self>,
        job: u64,
        summary: &'static str,
        error: Error,
        cx: &mut AsyncApp,
    ) {
        let Some(view) = this.upgrade() else {
            return;
        };
        view.update(cx, |view, cx| {
            view.finish_model_job(job, JobOutcome::Failed, cx);
            view.report_model_login(summary, error.to_string(), cx);
            view.reload_models(cx);
        });
    }

    fn cancel_model_login(&mut self, account: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        let cancelling = backend.model_login_cancel(account);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_CANCELLING_MODEL_SIGN_IN, cancelling, cx).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            if let Err(error) = outcome {
                view.update(cx, |view, cx| {
                    view.report_model_login(copy::MODEL_LOGIN_CANCEL_FAILED, error.to_string(), cx)
                });
            }
        })
        .detach();
    }

    pub(super) fn restart_model_refresh(&mut self, cx: &mut Context<Self>) {
        self.models.generation += 1;
        let generation = self.models.generation;
        if self.managed_page() != Some(ManagedPage::ModelProviders) {
            return;
        }
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(REFRESH_INTERVAL).await;
                let Some(view) = this.upgrade() else {
                    return;
                };
                let Some(loading) =
                    view.update(cx, |view, _| -> Option<RuntimeFuture<Vec<ManagedRow>>> {
                        let current = view.models.generation == generation
                            && view.managed_page() == Some(ManagedPage::ModelProviders);
                        let backend = view.backend.as_ref().filter(|_| current)?;
                        Some(backend.load(ManagedPage::ModelProviders, None))
                    })
                else {
                    return;
                };
                let outcome = loading.await;
                view.update(cx, |view, cx| view.apply_model_refresh(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn apply_model_refresh(
        &mut self,
        generation: u64,
        outcome: shared_errors::Result<Vec<ManagedRow>>,
        cx: &mut Context<Self>,
    ) {
        if self.models.generation != generation
            || self.managed_page() != Some(ManagedPage::ModelProviders)
        {
            return;
        }
        match outcome {
            Ok(rows) => {
                self.managed = Some((ManagedPage::ModelProviders, ManagedState::Loaded(rows)));
                cx.notify();
            }
            Err(error) => report_to(
                &self.messages,
                copy::MANAGED_LOAD_GROUP,
                MessageKind::SettingsFailed,
                Some(copy::page_label(ManagedPage::ModelProviders).to_owned()),
                copy::MANAGED_LOAD_FAILED,
                error.to_string(),
                cx,
            ),
        }
    }
}
