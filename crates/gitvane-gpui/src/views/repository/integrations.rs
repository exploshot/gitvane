use std::rc::Rc;

use gitvane_core::issue_trackers::PROJECT_LIST_INVALIDATED;
use gpui::prelude::*;
use gpui::{App, Context, Div, Entity};
use shared_errors::Error;
use shared_types::{RepositoryTrackerBinding, TrackerConnection, TrackerProjectLookupFailure};

use super::settings::stored;
use super::{RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::ActionHandler;
use crate::copy;
use crate::managed::{ManagedBackend, SetupFollowUps};
use crate::messages::MessageSeverity;
use crate::model::{
    AccountAction, AccountField, AccountForm, IntegrationKind, RepositorySettingsModel,
    RepositorySettingsTab, lookup_failure_detail,
};
use crate::organisms::{account_connect, tracker_connect, tracker_group};
use crate::runtime::RuntimeFuture;
use crate::views::PullRequestPanel;
use gpui_base::v_flex;

trait FollowUps {
    fn follow_ups(self) -> SetupFollowUps;
}

impl FollowUps for () {
    fn follow_ups(self) -> SetupFollowUps {
        SetupFollowUps::default()
    }
}

impl FollowUps for SetupFollowUps {
    fn follow_ups(self) -> SetupFollowUps {
        self
    }
}

pub(super) struct IntegrationsState {
    form: AccountForm,
    backend: Option<ManagedBackend>,
    pub(super) remaining: Option<TrackerConnection>,
    detection_generation: u64,
}

impl IntegrationsState {
    pub(super) fn new() -> Self {
        Self {
            form: AccountForm::default(),
            backend: None,
            remaining: None,
            detection_generation: 0,
        }
    }
}

impl RepositoryView {
    pub fn attach_saved_views(&mut self, panel: Entity<PullRequestPanel>, cx: &mut Context<Self>) {
        self.saved_views = panel.read(cx).saved_view_rows();
        cx.observe(&panel, |view, panel, cx| {
            let rows = panel.read(cx).saved_view_rows();
            if rows != view.saved_views {
                view.saved_views = rows;
                cx.notify();
            }
        })
        .detach();
    }

    pub fn attach_managed(&mut self, backend: ManagedBackend, cx: &mut Context<Self>) {
        self.load_tracker_bindings(&backend, cx);
        self.integrations.backend = Some(backend);
    }

    pub(super) fn reload_tracker_bindings(&mut self, cx: &mut Context<Self>) {
        if let Some(backend) = self.integrations.backend.clone() {
            self.detect_tracker_prefixes(&backend, true, cx);
        }
    }

    fn detect_tracker_prefixes(
        &mut self,
        backend: &ManagedBackend,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        self.integrations.detection_generation += 1;
        let generation = self.integrations.detection_generation;
        let detecting = backend.detected_tracker_bindings(self.path.clone(), refresh);
        self.spawn_tracked(
            copy::JOB_LOADING_TRACKER_BINDINGS,
            detecting,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(detected) if view.integrations.detection_generation == generation => {
                    view.settings.set_detected_prefixes(detected.bindings);
                    view.report_lookup_failures(&detected.lookup_failures, cx);
                }
                Err(error)
                    if view.integrations.detection_generation == generation
                        && !is_project_list_invalidated(&error) =>
                {
                    view.report_settings_read_error(copy::TRACKER_BINDINGS_LOAD_FAILED, &error, cx)
                }
                Ok(_) | Err(_) => {}
            },
        );
    }

    fn report_lookup_failures(
        &mut self,
        failures: &[TrackerProjectLookupFailure],
        cx: &mut Context<Self>,
    ) {
        if let Some(detail) = lookup_failure_detail(failures) {
            self.messages.update(cx, |messages, cx| {
                messages.push_severity(
                    MessageSeverity::Error,
                    copy::TRACKER_PROJECT_LOOKUP_FAILED,
                    Some(detail),
                    None,
                    cx,
                )
            });
        }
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
        self.detect_tracker_prefixes(backend, false, cx);
        let linking = self.runtime.linked_provider(self.path.clone());
        self.spawn_settings_read(
            copy::PROVIDER_LINK_JOB,
            copy::PROVIDER_LINK_FAILURE,
            linking,
            |model, linked| {
                model.set_provider(linked.map(|(repository, _)| repository));
                Ok(())
            },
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

    pub(super) fn integrations_sections(
        &self,
        first_index: usize,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        self.integrations.backend.as_ref()?;
        (self.settings.tab() == Some(RepositorySettingsTab::Integrations)).then(|| {
            let entity = cx.entity();
            let on_action: ActionHandler<AccountAction> = Rc::new(move |action, cx: &mut App| {
                entity.update(cx, |view, cx| view.integration_action(action, cx))
            });
            let form = &self.integrations.form;
            let trackers = tracker_group(
                &self.settings.tracker_rows(),
                first_index,
                &self.settings_handler(cx),
            );
            v_flex()
                .child(tracker_connect(
                    form,
                    trackers,
                    true,
                    self.leftover_credentials_pending(),
                    &on_action,
                ))
                .child(account_connect(form, form.visible(false), None, [], &on_action))
        })
    }

    fn integration_action(&mut self, action: AccountAction, cx: &mut Context<Self>) {
        let form = &mut self.integrations.form;
        match action {
            AccountAction::Toggle => form.toggle(form.visible(false)),
            AccountAction::SetMenu(menu) => form.set_menu(menu),
            AccountAction::PickKind(kind) => form.select_kind(kind),
            AccountAction::PickDeployment(deployment) => form.pick_deployment(deployment),
            AccountAction::PickTokenKind(kind) => form.pick_token_kind(kind),
            AccountAction::CancelEdit => form.close(),
            AccountAction::ConnectTracker => form.connect_tracker(),
            AccountAction::BindPrefixes => self.bind_prefixes(cx),
            AccountAction::ClearPrefixes => self.clear_prefixes(cx),
            AccountAction::Edit(field, text) => form.set_text(field, text),
            AccountAction::Submit => self.submit_integration(cx),
            AccountAction::SignIn(_)
            | AccountAction::CancelSignIn
            | AccountAction::OpenVerification
            | AccountAction::CopyCode
            | AccountAction::CycleScope => {}
            AccountAction::RemoveRemaining => self.remove_remaining(cx),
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
        self.integrations.remaining = None;
        let (connecting, failure) = backend.connect_account(request);
        self.spawn_integration_change(
            copy::JOB_CONNECTING_ACCOUNT,
            failure,
            connecting,
            AccountForm::close,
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
            _ => Ok(None),
        };
        match kind {
            Err(error) => self.report_operation_error(copy::ACCOUNT_CONNECT_FAILED, &error, cx),
            Ok(Some(kind)) => {
                self.integrations.form.select_kind(IntegrationKind::of_provider(kind))
            }
            Ok(None) => {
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
        let tracker = self.settings.tracker(connection_id).cloned();
        self.disconnect_tracker(tracker, cx);
    }

    fn leftover_credentials_pending(&self) -> bool {
        self.integrations
            .remaining
            .as_ref()
            .is_some_and(|tracker| self.settings.tracker(&tracker.connection_id).is_none())
    }

    fn remove_remaining(&mut self, cx: &mut Context<Self>) {
        let (Some(tracker), Some(backend)) =
            (self.integrations.remaining.take(), self.integrations.backend.clone())
        else {
            return self.report_integrations_unavailable(copy::TRACKER_REMOVE_FAILED, cx);
        };
        let removing = backend.remove_leftover_credentials(tracker);
        self.spawn_integration_change(
            copy::JOB_REMOVING_TRACKER,
            copy::TRACKER_REMOVE_FAILED,
            removing,
            |_| {},
            cx,
        );
    }

    fn disconnect_tracker(&mut self, tracker: Option<TrackerConnection>, cx: &mut Context<Self>) {
        let (Some(tracker), Some(backend)) = (tracker, self.integrations.backend.clone()) else {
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
        self.spawn_tracked(job, change, cx, move |view, outcome, cx| {
            view.load_integrations(cx);
            match outcome {
                Ok(done) => {
                    on_success(&mut view.integrations.form);
                    cx.emit(RepositoryEvent::AccountsChanged);
                    let follow_ups = done.follow_ups();
                    view.integrations.remaining = follow_ups.partial;
                    for (summary, error) in follow_ups.reports {
                        view.report_operation_error(summary, &error, cx);
                    }
                }
                Err(error) => view.report_operation_error(failure, &error, cx),
            }
            cx.notify();
        });
    }
}

fn is_project_list_invalidated(error: &Error) -> bool {
    matches!(error, Error::Validation { reason } if reason == PROJECT_LIST_INVALIDATED)
}
