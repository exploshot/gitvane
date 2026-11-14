use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    WeakEntity, div,
};
use shared_errors::Error;
use shared_types::RepositoryTrackerBinding;

use super::settings::stored;
use super::{RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::{ActionHandler, FieldKey, field_key};
use crate::copy;
use crate::jobs::track;
use crate::managed::{ManagedBackend, SetupFollowUps};
use crate::model::{
    AccountAction, AccountField, AccountForm, IntegrationKind, RepositorySettingsModel,
    RepositorySettingsTab,
};
use crate::organisms::{account_connect, tracker_connect, tracker_rows};
use crate::runtime::RuntimeFuture;

trait FollowUps {
    fn follow_ups(self) -> SetupFollowUps;
}

impl FollowUps for () {
    fn follow_ups(self) -> SetupFollowUps {
        Vec::new()
    }
}

impl FollowUps for SetupFollowUps {
    fn follow_ups(self) -> SetupFollowUps {
        self
    }
}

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
    pub fn attach_managed(&mut self, backend: ManagedBackend, cx: &mut Context<Self>) {
        self.load_tracker_bindings(&backend, cx);
        self.integrations.backend = Some(backend);
    }

    fn load_tracker_bindings(&mut self, backend: &ManagedBackend, cx: &mut Context<Self>) {
        let bindings = backend.tracker_bindings(self.path.clone());
        self.spawn_settings_read(
            copy::JOB_LOADING_TRACKER_BINDINGS,
            copy::TRACKER_BINDINGS_LOAD_FAILED,
            bindings,
            stored(RepositorySettingsModel::set_bindings),
            cx,
        );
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
        let Some(backend) = self.integrations_backend(copy::TRACKERS_LOAD_FAILED, cx) else {
            return;
        };
        let listing = backend.trackers();
        self.spawn_settings_read(
            copy::JOB_LOADING_TRACKERS,
            copy::TRACKERS_LOAD_FAILED,
            listing,
            stored(RepositorySettingsModel::set_trackers),
            cx,
        );
        self.load_tracker_bindings(&backend, cx);
    }

    fn integrations_backend(
        &mut self,
        summary: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<ManagedBackend> {
        let backend = self.integrations.backend.clone();
        if backend.is_none() {
            self.report_integrations_unavailable(summary, cx);
        }
        backend
    }

    fn editing_backend(
        &mut self,
        summary: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<(ManagedBackend, String)> {
        let backend = self.integrations_backend(summary, cx)?;
        let editing = self.integrations.form.editing().map(str::to_owned);
        if editing.is_none() {
            self.report_integrations_unavailable(summary, cx);
        }
        editing.map(|connection_id| (backend, connection_id))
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
            let first_index = match &self.state {
                RepositoryState::Ready(data) => self.settings.integrations(&data.remotes).len(),
                _ => 0,
            };
            let trackers = tracker_rows(
                &self.settings.tracker_rows(),
                first_index,
                &self.settings_handler(cx),
            );
            div()
                .flex()
                .flex_col()
                .track_focus(&focus)
                .child(tracker_connect(form, trackers, &on_action))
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
        let text = self.integrations.form.text(field);
        match field_key(text, &event.keystroke, field.multiline()) {
            FieldKey::Submit if field == AccountField::Prefixes => self.bind_prefixes(cx),
            FieldKey::Submit => self.submit_integration(cx),
            FieldKey::Next => self.integrations.form.focus_next(),
            FieldKey::Leave => self.integrations.form.focus(None),
            FieldKey::Edit(edited) => self.integrations.form.set_text(field, edited),
            FieldKey::Idle => {}
        }
        cx.notify();
    }

    fn integration_action(&mut self, action: AccountAction, cx: &mut Context<Self>) {
        let form = &mut self.integrations.form;
        match action {
            AccountAction::Toggle => form.toggle(form.visible(false)),
            AccountAction::SetMenu(menu) => form.set_menu(menu),
            AccountAction::PickKind(kind) => form.select_kind(kind),
            AccountAction::PickDeployment(deployment) => form.pick_deployment(deployment),
            AccountAction::PickTokenKind(kind) => form.pick_token_kind(kind),
            AccountAction::CancelEdit => form.cancel_edit(),
            AccountAction::ConnectTracker => form.connect_tracker(),
            AccountAction::BindPrefixes => self.bind_prefixes(cx),
            AccountAction::ClearPrefixes => self.clear_prefixes(cx),
            AccountAction::Focus(field) => form.focus(Some(field)),
            AccountAction::Submit => self.submit_integration(cx),
            AccountAction::SignIn(_)
            | AccountAction::CancelSignIn
            | AccountAction::OpenVerification
            | AccountAction::CopyCode
            | AccountAction::CycleScope => {}
        }
        cx.notify();
    }

    fn submit_integration(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.integrations_backend(copy::ACCOUNT_CONNECT_FAILED, cx) else {
            return;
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
        let (connecting, failure) = backend.connect_account(request);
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

    pub(super) fn edit_tracker(&mut self, connection_id: &str, cx: &mut Context<Self>) {
        match self.settings.tracker(connection_id) {
            Some(tracker) => {
                self.integrations.form.begin_edit(tracker, self.settings.binding(connection_id));
            }
            None => self.report_integrations_unavailable(copy::TRACKER_EDIT_FAILED, cx),
        }
    }

    fn bind_prefixes(&mut self, cx: &mut Context<Self>) {
        let Some((backend, connection_id)) = self.editing_backend(copy::TRACKER_BIND_FAILED, cx)
        else {
            return;
        };
        let prefixes = self.integrations.form.prefix_keys();
        if prefixes.is_empty() {
            let error = Error::Validation {
                reason: copy::account_field_required(AccountField::Prefixes.label()),
            };
            return self.report_operation_error(copy::ACCOUNT_FORM_INCOMPLETE, &error, cx);
        }
        let binding = RepositoryTrackerBinding {
            repository_path: self.path.display().to_string(),
            connection_id,
            prefixes,
        };
        let binding_change = backend.bind_tracker(binding);
        self.spawn_integration_change(
            copy::JOB_BINDING_TRACKER,
            copy::TRACKER_BIND_FAILED,
            binding_change,
            |_| {},
            cx,
        );
    }

    fn clear_prefixes(&mut self, cx: &mut Context<Self>) {
        let Some((backend, connection_id)) = self.editing_backend(copy::TRACKER_UNBIND_FAILED, cx)
        else {
            return;
        };
        let unbinding = backend.unbind_tracker(self.path.display().to_string(), connection_id);
        self.spawn_integration_change(
            copy::JOB_UNBINDING_TRACKER,
            copy::TRACKER_UNBIND_FAILED,
            unbinding,
            |form| form.set_text(AccountField::Prefixes, String::new()),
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

    fn spawn_integration_change<T: FollowUps + Send + 'static>(
        &mut self,
        job: &'static str,
        failure: &'static str,
        change: RuntimeFuture<T>,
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
                        Ok(done) => {
                            on_success(&mut view.integrations.form);
                            cx.emit(RepositoryEvent::AccountsChanged);
                            for (summary, error) in done.follow_ups() {
                                view.report_operation_error(summary, &error, cx);
                            }
                        }
                        Err(error) => view.report_operation_error(failure, &error, cx),
                    }
                    view.load_integrations(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
