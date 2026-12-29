use std::collections::HashSet;
use std::rc::Rc;

use gitvane_core::model_providers::{
    LoginTarget, ModelProviderLoginPhase, ModelProviderLoginStatus, login_failure,
    openai_keys_enabled,
};
use gitvane_core::vm_sign_in::takes_pasted_code;
use gpui::prelude::*;
use gpui::{AnyElement, AsyncApp, ClipboardItem, Context, Div, SharedString, WeakEntity, Window};
use shared_errors::Error;
use shared_types::AgentRunId;
use shared_types::account_registry::AccountToolKind;
use shared_types::settings_schema::SettingScope;

use super::{SettingsView, report_row_failures, report_to};
use crate::atoms::ActionHandler;
use crate::atoms::muted_text;
use crate::copy;
use crate::element_ids;
use crate::jobs::JobOutcome;
use crate::managed::ManagedBackend;
use crate::messages::{MessageKind, MessageSeverity, deliver_from_task, guest_image_refused};
use crate::model::{
    ManagedCommand, ManagedPage, ManagedRow, ManagedState, ModelBusy, ModelForm, ModelFormAction,
};
use crate::molecules::{described_group, managed_row, settings_group, settings_groups};
use crate::organisms::{model_provider_dialog, model_provider_form};
use crate::runtime::RuntimeFuture;
use crate::theme;
use crate::views::open_external;

fn login_failed_summary(claim: &ManagedCommand) -> &'static str {
    match claim.virtual_machine_sign_in() {
        Some(AccountToolKind::Antigravity) => copy::MODEL_ANTIGRAVITY_LOGIN_FAILED,
        Some(AccountToolKind::ClaudeCode | AccountToolKind::Codex) => copy::MODEL_VM_LOGIN_FAILED,
        None => copy::MODEL_LOGIN_FAILED,
    }
}

struct LoginEnd {
    outcome: JobOutcome,
    report: Option<(&'static str, Error)>,
}

impl LoginEnd {
    fn quiet(outcome: JobOutcome) -> Self {
        Self { outcome, report: None }
    }

    fn failed(summary: &'static str, error: Error) -> Self {
        Self { outcome: JobOutcome::Failed, report: Some((summary, error)) }
    }

    fn of(claim: &ManagedCommand, status: &ModelProviderLoginStatus) -> Option<Self> {
        match status.phase {
            ModelProviderLoginPhase::Running => None,
            ModelProviderLoginPhase::SignedIn => Some(Self::quiet(JobOutcome::Finished)),
            ModelProviderLoginPhase::Cancelled => Some(Self::quiet(JobOutcome::Cancelled)),
            ModelProviderLoginPhase::Failed => {
                Some(Self::failed(login_failed_summary(claim), login_failure(status)))
            }
            ModelProviderLoginPhase::Unavailable => Some(Self::failed(
                copy::MODEL_LOGIN_UNAVAILABLE,
                Error::ModelProviderLoginUnavailable,
            )),
        }
    }
}

#[derive(Default)]
pub(super) struct ModelProvidersState {
    form: ModelForm,
    generation: u64,
    active_runs: HashSet<AgentRunId>,
    pub(super) busy: ModelBusy,
    menu: Option<String>,
}

impl ModelProvidersState {
    pub(super) fn menu(&self) -> Option<&str> {
        self.menu.as_deref()
    }

    pub(super) fn set_menu(&mut self, row: Option<String>) {
        self.menu = row;
    }
}

impl SettingsView {
    fn model_form_handler(cx: &mut Context<Self>) -> ActionHandler<ModelFormAction> {
        let entity = cx.entity();
        Rc::new(move |action, cx| entity.update(cx, |view, cx| view.model_form_action(action, cx)))
    }

    pub(super) fn model_providers_section(&self, cx: &mut Context<Self>) -> Div {
        model_provider_form(&self.models.form, &Self::model_form_handler(cx))
    }

    pub(super) fn model_provider_groups(&self, rows: &[ManagedRow], cx: &mut Context<Self>) -> Div {
        let (summary, rows): (Vec<_>, Vec<_>) =
            rows.iter().partition(|row| row.id == element_ids::MODEL_CAPACITY_ID);
        let (offers, accounts): (Vec<_>, Vec<_>) =
            rows.into_iter().partition(|row| element_ids::MODEL_OFFER_IDS.contains(&&*row.id));
        let line = summary
            .first()
            .map(|row| muted_text(SharedString::from(row.title.clone())).into_any_element());
        let on_command = Self::command_handler(cx);
        let render = |row: &ManagedRow| {
            managed_row(row, &on_command, &self.models.busy, self.models.menu()).into_any_element()
        };
        let accounts: Vec<AnyElement> = accounts.into_iter().map(render).collect();
        let offers: Vec<AnyElement> = offers.into_iter().map(render).collect();
        settings_groups([
            described_group(
                copy::MODEL_ACCOUNTS_TITLE,
                &copy::ABOUT_ROW_MODEL_CAPACITY,
                line,
                accounts,
            )
            .into_any_element(),
            settings_group(copy::MODEL_ADD_SECTION, None, offers).into_any_element(),
        ])
    }

    pub(super) fn model_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let on_action = Self::model_form_handler(cx);
        let dialog = (self.managed_page() == Some(ManagedPage::ModelProviders))
            .then(|| model_provider_dialog(&self.models.form, &self.model_focus.trap, &on_action))
            .flatten();
        self.model_focus.follow(dialog.is_some(), window, cx);
        dialog
    }

    pub fn model_form_action(&mut self, action: ModelFormAction, cx: &mut Context<Self>) {
        let form = &mut self.models.form;
        match action {
            ModelFormAction::OpenAdd => form.open_add(openai_keys_enabled()),
            ModelFormAction::Edit(field, text) => form.set_text(field, text),
            ModelFormAction::SetLaneMenu(open) => form.set_lane_menu(open),
            ModelFormAction::PickLane(lane) => form.pick_lane(lane),
            ModelFormAction::FewerRuns => form.fewer_runs(),
            ModelFormAction::MoreRuns => form.more_runs(),
            ModelFormAction::Submit => self.submit_model_form(cx),
            ModelFormAction::Cancel => form.close(),
        }
        cx.notify();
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
            ManagedCommand::BeginRemoveModel { account, label, revision } => {
                self.models.form.open_remove(account.clone(), label.clone(), revision.clone());
            }
            ManagedCommand::BeginModelLimit { account, limit, revision } => {
                self.models.form.open_limit(account.clone(), *limit, revision.clone());
            }
            ManagedCommand::BeginReplaceModelKey(account) => {
                self.models.form.open_replace_key(account.clone());
            }
            ManagedCommand::OpenLink(url) => open_external(
                Ok(Some(url.clone())),
                copy::MODEL_LINK_FAILED,
                &self.messages,
                None,
                cx,
            ),
            ManagedCommand::BeginAddModelKey => {
                self.model_form_action(ModelFormAction::OpenAdd, cx)
            }
            ManagedCommand::ConnectModel(tool) => self.begin_model_login(command, *tool, None, cx),
            ManagedCommand::SignInModel { account, tool, .. } => {
                self.begin_model_login(command, *tool, Some(account.clone()), cx)
            }
            ManagedCommand::BeginAntigravityTerms { account } => {
                self.models.form.open_antigravity_terms(account.clone());
            }
            ManagedCommand::ConfirmAntigravityTerms { account } => {
                let tool = AccountToolKind::Antigravity;
                self.begin_model_login(command, tool, account.clone(), cx)
            }
            ManagedCommand::CancelModelLogin(account) => {
                self.cancel_model_login(account.clone(), cx)
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn report_model_login(
        &self,
        summary: &'static str,
        detail: String,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn reload_models(&mut self, cx: &mut Context<Self>) {
        if self.managed_page() == Some(ManagedPage::ModelProviders) {
            self.load_managed(ManagedPage::ModelProviders, cx);
        }
    }

    fn begin_model_login(
        &mut self,
        claim: &ManagedCommand,
        tool: AccountToolKind,
        existing: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let (Some(backend), Some(place)) = (self.backend.clone(), claim.sign_in_place()) else {
            return;
        };
        self.models.busy.begin(claim);
        let claim = claim.clone();
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        let job = jobs.update(cx, |jobs, cx| jobs.start(copy::JOB_MODEL_SIGNING_IN, cx));
        let accepts_terms = matches!(claim, ManagedCommand::ConfirmAntigravityTerms { .. });
        let target = LoginTarget { tool, existing, place };
        let beginning = backend.model_login_begin(target, accepts_terms);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut watched = None;
            let ended = Self::drive_model_login(
                &this,
                &backend,
                (job, &claim),
                beginning,
                &mut watched,
                cx,
            )
            .await;
            let account = watched.clone();
            let forgotten = match watched {
                Some(account) => backend.model_login_forget(&account),
                None => Ok(()),
            };
            let end = match forgotten {
                Ok(()) => ended,
                Err(error) => LoginEnd::failed(copy::MODEL_LOGIN_POLL_FAILED, error),
            };
            match this.upgrade() {
                Some(view) => view.update(cx, |view, cx| {
                    view.finish_model_login(&claim, account.as_deref(), job, end, cx)
                }),
                None => {
                    if let Err(error) =
                        jobs.update(cx, |jobs, cx| jobs.finish(job, end.outcome, cx))
                    {
                        deliver_from_task(
                            &messages,
                            copy::JOB_UNTRACKED,
                            Some(error.to_string()),
                            cx,
                        );
                    }
                }
            }
        })
        .detach();
    }

    async fn drive_model_login(
        this: &WeakEntity<Self>,
        backend: &ManagedBackend,
        (job, claim): (u64, &ManagedCommand),
        beginning: RuntimeFuture<ModelProviderLoginStatus>,
        watched: &mut Option<String>,
        cx: &mut AsyncApp,
    ) -> LoginEnd {
        let mut status = match beginning.await {
            Ok(status) => status,
            Err(error) => return LoginEnd::failed(login_failed_summary(claim), error),
        };
        let mut shown = None;
        let mut page_reported = false;
        loop {
            let Some(view) = this.upgrade() else {
                return LoginEnd::quiet(JobOutcome::Cancelled);
            };
            let ended = LoginEnd::of(claim, &status);
            let seen = Some((
                status.phase,
                status.terminal_fallback,
                status.sign_in_url.is_some(),
                status.page_url.is_some(),
                status.sign_in_step,
            ));
            if ended.is_none() && shown != seen {
                view.update(cx, |view, cx| {
                    view.name_model_login_job(claim, job, &status, cx);
                    view.reload_models(cx);
                });
            }
            shown = seen;
            view.update(cx, |view, cx| {
                view.sign_in.update(cx, |sign_in, cx| sign_in.follow(claim, &status, cx))
            });
            if ended.is_none() && status.page_failed && !page_reported {
                page_reported = true;
                view.update(cx, |view, cx| {
                    view.report_model_login(
                        copy::MODEL_LOGIN_PAGE_NOT_OPENED,
                        Error::ModelProviderLoginBrowserUnavailable.to_string(),
                        cx,
                    )
                });
            }
            if let Some(end) = ended {
                return end;
            }
            let Some(account) = status.account_id.clone() else {
                return LoginEnd::failed(
                    copy::MODEL_LOGIN_POLL_FAILED,
                    Error::ModelProviderLoginFailed,
                );
            };
            *watched = Some(account.clone());
            cx.background_executor().timer(theme::MODEL_LOGIN_POLL_INTERVAL).await;
            status = match backend.model_login_poll(account).await {
                Ok(status) => status,
                Err(error) => return LoginEnd::failed(copy::MODEL_LOGIN_POLL_FAILED, error),
            };
        }
    }

    fn name_model_login_job(
        &self,
        claim: &ManagedCommand,
        job: u64,
        status: &ModelProviderLoginStatus,
        cx: &mut Context<Self>,
    ) {
        let Some(tool) = claim.virtual_machine_sign_in() else {
            return;
        };
        let label = match status.sign_in_url {
            Some(_) if takes_pasted_code(tool) => copy::MODEL_ANTIGRAVITY_WAITING,
            Some(_) => copy::MODEL_WAITING,
            None => copy::antigravity_step(status.sign_in_step),
        };
        if let Err(error) = self.jobs.update(cx, |jobs, cx| jobs.revise(job, label, Vec::new(), cx))
        {
            self.report_model_login(copy::JOB_UNTRACKED, error.to_string(), cx);
        }
    }

    fn finish_model_login(
        &mut self,
        claim: &ManagedCommand,
        account: Option<&str>,
        job: u64,
        end: LoginEnd,
        cx: &mut Context<Self>,
    ) {
        self.models.busy.end(claim);
        let failed = end.outcome == JobOutcome::Failed;
        if let Some(account) = account {
            self.sign_in.update(cx, |sign_in, cx| sign_in.finish(account, failed, cx));
        }
        if end.outcome == JobOutcome::Finished
            && let Some(tool) = claim.virtual_machine_sign_in()
        {
            self.messages.update(cx, |messages, cx| {
                let severity = MessageSeverity::Info;
                messages.push_severity(severity, copy::sign_in_done(tool), None, None, cx)
            });
        }
        self.finish_model_job(job, end.outcome, cx);
        match end.report {
            Some((summary, error)) if guest_image_refused(&error) => {
                self.messages.update(cx, |messages, cx| messages.push_error(summary, &error, cx))
            }
            Some((summary, error)) => self.report_model_login(summary, error.to_string(), cx),
            None if end.outcome == JobOutcome::Finished => self
                .messages
                .update(cx, |messages, cx| messages.dismiss_group(copy::MODEL_LOGIN_GROUP, cx)),
            None => {}
        }
        self.reload_models(cx);
        cx.notify();
    }

    fn cancel_model_login(&mut self, account: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let cancelling = backend.model_login_cancel(account);
        self.spawn_tracked(
            copy::JOB_CANCELLING_MODEL_SIGN_IN,
            cancelling,
            cx,
            |view, outcome, cx| {
                if let Err(error) = outcome {
                    view.report_model_login(copy::MODEL_LOGIN_CANCEL_FAILED, error.to_string(), cx);
                }
            },
        );
    }

    pub(super) fn restart_model_refresh(&mut self, cx: &mut Context<Self>) {
        self.models.generation += 1;
        let generation = self.models.generation;
        if self.managed_page() != Some(ManagedPage::ModelProviders) {
            return;
        }
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(theme::MODEL_REFRESH_INTERVAL).await;
                let Some(view) = this.upgrade() else {
                    return;
                };
                let Some(loading) = view.update(cx, |view, _| view.model_refresh_load(generation))
                else {
                    return;
                };
                let outcome = loading.await;
                view.update(cx, |view, cx| view.apply_model_refresh(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn model_refresh_load(&self, generation: u64) -> Option<RuntimeFuture<Vec<ManagedRow>>> {
        let current = self.models.generation == generation
            && self.managed_page() == Some(ManagedPage::ModelProviders);
        let backend = self.backend.as_ref().filter(|_| current)?;
        Some(backend.load(ManagedPage::ModelProviders, None, SettingScope::Global))
    }

    pub(crate) fn agent_runs_changed(
        &mut self,
        active: HashSet<AgentRunId>,
        cx: &mut Context<Self>,
    ) {
        if self.models.active_runs == active {
            return;
        }
        self.models.active_runs = active;
        let generation = self.models.generation;
        let Some(loading) = self.model_refresh_load(generation) else {
            return;
        };
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            if let Some(view) = this.upgrade() {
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
                report_row_failures(&self.messages, &rows, cx);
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
