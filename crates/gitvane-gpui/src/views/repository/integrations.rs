use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    WeakEntity, div,
};
use shared_errors::Error;

use super::settings::stored;
use super::{RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::{ActionHandler, edited_text};
use crate::copy;
use crate::element_ids::{KEY_ENTER, KEY_ESCAPE, KEY_TAB};
use crate::jobs::track;
use crate::managed::ManagedBackend;
use crate::model::{
    AccountAction, AccountForm, AccountRequest, IntegrationKind, RepositorySettingsModel,
    RepositorySettingsTab,
};
use crate::organisms::account_connect;
use crate::runtime::RuntimeFuture;

pub(super) struct IntegrationsState {
    form: AccountForm,
    focus: FocusHandle,
    backend: Option<ManagedBackend>,
}

impl IntegrationsState {
    pub(super) fn new(focus: FocusHandle) -> Self {
        Self { form: AccountForm::default(), focus, backend: None }
    }
}

impl RepositoryView {
    pub fn attach_managed(&mut self, backend: ManagedBackend) {
        self.integrations.backend = Some(backend);
    }

    pub(super) fn load_integrations(&mut self, cx: &mut Context<Self>) {
        let reading = self.runtime.provider_accounts();
        self.spawn_settings_read(
            copy::JOB_LOADING_ACCOUNTS,
            copy::ACCOUNTS_LOAD_FAILED,
            reading,
            stored(RepositorySettingsModel::set_accounts),
            cx,
        );
        match &self.integrations.backend {
            Some(backend) => {
                let listing = backend.trackers();
                self.spawn_settings_read(
                    copy::JOB_LOADING_TRACKERS,
                    copy::TRACKERS_LOAD_FAILED,
                    listing,
                    stored(RepositorySettingsModel::set_trackers),
                    cx,
                );
            }
            None => self.report_integrations_unavailable(copy::TRACKERS_LOAD_FAILED, cx),
        }
    }

    pub(super) fn integrations_sections(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.integrations.backend.as_ref()?;
        (self.settings.tab() == Some(RepositorySettingsTab::Integrations)).then(|| {
            let entity = cx.entity();
            let on_action: ActionHandler<AccountAction> = Rc::new(move |action, cx: &mut App| {
                entity.update(cx, |view, cx| view.integration_action(action, cx))
            });
            let focus = self.integrations.focus.clone();
            let form = &self.integrations.form;
            div()
                .track_focus(&focus)
                .child(account_connect(form, form.visible(false), None, &on_action))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        window.focus(&this.integrations.focus, cx)
                    }),
                )
                .on_key_down(
                    cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        this.integration_key(event, cx)
                    }),
                )
        })
    }

    fn integration_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(field) = self.integrations.form.focused() else {
            return;
        };
        match event.keystroke.key.as_str() {
            KEY_ENTER if !field.multiline() => self.submit_integration(cx),
            KEY_TAB => self.integrations.form.focus_next(),
            KEY_ESCAPE => self.integrations.form.focus(None),
            _ => {
                let text = self.integrations.form.text(field);
                if let Some(edited) = edited_text(text, &event.keystroke, field.multiline()) {
                    self.integrations.form.set_text(field, edited);
                }
            }
        }
        cx.notify();
    }

    fn integration_action(&mut self, action: AccountAction, cx: &mut Context<Self>) {
        let form = &mut self.integrations.form;
        match action {
            AccountAction::Toggle => form.toggle(form.visible(false)),
            AccountAction::CycleKind => form.cycle_kind(),
            AccountAction::CycleDeployment => form.cycle_deployment(),
            AccountAction::CycleTokenKind => form.cycle_token_kind(),
            AccountAction::Focus(field) => form.focus(Some(field)),
            AccountAction::Submit => self.submit_integration(cx),
            AccountAction::SignIn
            | AccountAction::CancelSignIn
            | AccountAction::OpenVerification
            | AccountAction::CopyCode
            | AccountAction::CycleScope => {}
        }
        cx.notify();
    }

    fn submit_integration(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.integrations.backend.clone() else {
            return self.report_integrations_unavailable(copy::ACCOUNT_CONNECT_FAILED, cx);
        };
        let request = match self.integrations.form.request() {
            Ok(request) => request,
            Err(field) => {
                let error =
                    Error::Validation { reason: copy::account_field_required(field.label()) };
                self.report_operation_error(copy::ACCOUNT_FORM_INCOMPLETE, &error, cx);
                return;
            }
        };
        self.integrations.form.clear_token();
        let (connecting, failure) = match request {
            AccountRequest::Provider(request) => {
                (backend.connect(request), copy::ACCOUNT_CONNECT_FAILED)
            }
            AccountRequest::Tracker(request) => {
                (backend.connect_tracker(request), copy::TRACKER_CONNECT_FAILED)
            }
        };
        self.spawn_integration_change(
            copy::JOB_CONNECTING_ACCOUNT,
            failure,
            connecting,
            |form| form.toggle(true),
            cx,
        );
    }

    fn report_integrations_unavailable(&mut self, summary: &'static str, cx: &mut Context<Self>) {
        let error = Error::Validation { reason: copy::INTEGRATIONS_UNAVAILABLE.to_owned() };
        self.report_operation_error(summary, &error, cx);
    }

    pub(super) fn connect_remote(&mut self, remote: &str, cx: &mut Context<Self>) {
        let kind = match &self.state {
            RepositoryState::Ready(data) => self.settings.connect_kind(&data.remotes, remote),
            _ => None,
        };
        match kind {
            Some(kind) => self.integrations.form.select_kind(IntegrationKind::of_provider(kind)),
            None => {
                let error =
                    Error::Validation { reason: copy::CONNECT_REMOTE_UNAVAILABLE.to_owned() };
                self.report_operation_error(copy::ACCOUNT_CONNECT_FAILED, &error, cx);
            }
        }
    }

    pub(super) fn disconnect_remote(&mut self, remote: &str, cx: &mut Context<Self>) {
        let (RepositoryState::Ready(data), Some(backend)) =
            (&self.state, self.integrations.backend.clone())
        else {
            return self.report_integrations_unavailable(copy::ACCOUNT_DISCONNECT_FAILED, cx);
        };
        let targets = match self.settings.disconnect_targets(&data.remotes, remote) {
            Ok(targets) => targets,
            Err(error) => {
                return self.report_operation_error(copy::ACCOUNT_DISCONNECT_FAILED, &error, cx);
            }
        };
        let disconnecting = backend.disconnect_accounts(targets);
        self.spawn_integration_change(
            copy::JOB_DISCONNECTING_ACCOUNT,
            copy::ACCOUNT_DISCONNECT_FAILED,
            disconnecting,
            |_| {},
            cx,
        );
    }

    pub(super) fn remove_tracker(&mut self, connection_id: &str, cx: &mut Context<Self>) {
        let (Some(tracker), Some(backend)) =
            (self.settings.tracker(connection_id).cloned(), self.integrations.backend.clone())
        else {
            return self.report_integrations_unavailable(copy::TRACKER_REMOVE_FAILED, cx);
        };
        let removing = backend.disconnect_tracker(tracker);
        self.spawn_integration_change(
            copy::JOB_REMOVING_TRACKER,
            copy::TRACKER_REMOVE_FAILED,
            removing,
            |_| {},
            cx,
        );
    }

    fn spawn_integration_change(
        &mut self,
        job: &'static str,
        failure: &'static str,
        change: RuntimeFuture<()>,
        on_success: fn(&mut AccountForm),
        cx: &mut Context<Self>,
    ) {
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, job, change, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(()) => {
                            on_success(&mut view.integrations.form);
                            cx.emit(RepositoryEvent::AccountsChanged);
                        }
                        Err(error) => view.report_operation_error(failure, &error, cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
