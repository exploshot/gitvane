use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Div, Entity, Window};
use shared_errors::Error;
use shared_types::endpoint::is_remote_endpoint;
use shared_types::{RepositoryTrackerBinding, TrackerConnection};

use super::settings::stored;
use super::{RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::ActionHandler;
use crate::copy;
use crate::managed::{ManagedBackend, SetupFollowUps};
use crate::model::{
    AccountAction, AccountField, AccountForm, IntegrationKind, RepositorySettingsModel,
    RepositorySettingsTab,
};
use crate::molecules::DialogFocus;
use crate::organisms::{account_connect, account_dialog, tracker_connect, tracker_group};
use crate::runtime::RuntimeFuture;
use crate::views::agents::AgentsView;
use crate::views::{PullRequestPanel, SpacesView};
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
    focus: DialogFocus,
    backend: Option<ManagedBackend>,
    spaces: Option<Entity<SpacesView>>,
    pub(super) remaining: Option<TrackerConnection>,
    detection_generation: u64,
}

impl IntegrationsState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            form: AccountForm::default(),
            focus: DialogFocus::new(cx),
            backend: None,
            spaces: None,
            remaining: None,
            detection_generation: 0,
        }
    }
}

impl RepositoryView {
    pub fn attach_agents(&mut self, agents: Entity<AgentsView>, cx: &mut Context<Self>) {
        let mut counted = agents.read(cx).repository_needs_you_count();
        self.run_titles = agents.read(cx).run_titles();
        cx.observe(&agents, move |view, agents, cx| {
            let titles = agents.read(cx).run_titles();
            if titles != view.run_titles {
                view.run_titles = titles;
                cx.notify();
            }
            let needs_you = agents.read(cx).repository_needs_you_count();
            if needs_you != counted {
                counted = needs_you;
                cx.notify();
            }
        })
        .detach();
        self.agents = Some(agents);
    }

    pub fn attach_saved_views(&mut self, panel: Entity<PullRequestPanel>, cx: &mut Context<Self>) {
        self.saved_views = panel.read(cx).saved_view_rows();
        cx.observe(&panel, |view, panel, cx| {
            let rows = panel.read(cx).saved_view_rows();
            if rows != view.saved_views {
                view.saved_views = rows;
                view.sync_present_sections(cx);
                cx.notify();
            }
        })
        .detach();
    }

    pub fn attach_managed(&mut self, backend: ManagedBackend, cx: &mut Context<Self>) {
        self.load_tracker_connections(&backend, cx);
        self.integrations.backend = Some(backend);
        if !self.open_deferred {
            self.load_attached_tracker_bindings(false, cx);
        }
    }

    pub(super) fn managed_backend(&self) -> Option<ManagedBackend> {
        self.integrations.backend.clone()
    }

    pub fn attach_spaces(&mut self, spaces: Entity<SpacesView>, cx: &mut Context<Self>) {
        cx.observe(&spaces, |_, _, cx| cx.notify()).detach();
        self.integrations.spaces = Some(spaces);
    }

    fn space_path(&self) -> Option<&str> {
        self.path.to_str().filter(|path| !is_remote_endpoint(path))
    }

    pub(super) fn load_attached_tracker_bindings(&mut self, refresh: bool, cx: &mut Context<Self>) {
        if let Some(backend) = self.integrations.backend.clone() {
            self.load_tracker_bindings(&backend, refresh, cx);
        }
    }

    fn load_tracker_connections(&mut self, backend: &ManagedBackend, cx: &mut Context<Self>) {
        let listing = backend.trackers();
        self.spawn_settings_read(
            copy::JOB_LOADING_TRACKERS,
            copy::TRACKERS_LOAD_FAILED,
            listing,
            stored(RepositorySettingsModel::set_trackers),
            cx,
        );
    }

    fn load_tracker_bindings(
        &mut self,
        backend: &ManagedBackend,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        let stored_bindings = backend.tracker_bindings(self.path.clone());
        self.spawn_settings_read(
            copy::JOB_LOADING_TRACKER_BINDINGS,
            copy::TRACKER_BINDINGS_LOAD_FAILED,
            stored_bindings,
            stored(RepositorySettingsModel::set_bindings),
            cx,
        );
        self.integrations.detection_generation += 1;
        let generation = self.integrations.detection_generation;
        let detecting = backend.detected_tracker_bindings(self.path.clone(), refresh);
        self.spawn_guarded_settings_read(
            copy::JOB_DETECTING_TRACKER_BINDINGS,
            copy::TRACKER_BINDINGS_LOAD_FAILED,
            detecting,
            stored(RepositorySettingsModel::set_detected),
            move |view| view.integrations.detection_generation != generation,
            cx,
        );
    }

    pub(super) fn load_integrations(&mut self, cx: &mut Context<Self>) {
        if let (Some(spaces), Some(path)) = (&self.integrations.spaces, self.space_path()) {
            spaces.update(cx, |spaces, cx| spaces.load_link(path.to_owned(), cx));
        }
        let reading = self.runtime.provider_accounts();
        self.spawn_tracked(copy::JOB_LOADING_ACCOUNTS, reading, cx, |view, outcome, cx| {
            match outcome {
                Ok(loaded) => {
                    view.settings.set_accounts(loaded.accounts);
                    for failure in &loaded.unavailable {
                        view.report_operation_error(copy::ACCOUNTS_LOAD_FAILED, &failure.error, cx);
                    }
                }
                Err(error) => view.report_operation_error(copy::ACCOUNTS_LOAD_FAILED, &error, cx),
            }
            cx.notify();
        });
        let Some(backend) = self.integrations_backend(copy::TRACKERS_LOAD_FAILED, cx) else {
            return;
        };
        self.load_tracker_connections(&backend, cx);
        self.load_tracker_bindings(&backend, false, cx);
        self.resolve_picture_origin(cx);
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

    fn integration_handler(cx: &mut Context<Self>) -> ActionHandler<AccountAction> {
        let entity = cx.entity();
        Rc::new(move |action, cx: &mut App| {
            entity.update(cx, |view, cx| view.integration_action(action, cx))
        })
    }

    pub(super) fn account_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.integrations.form.is_open()
            && !SpacesView::is_open(self.integrations.spaces.as_ref(), cx);
        self.integrations.focus.follow(open, window, cx);
        open.then(|| {
            let on_action = Self::integration_handler(cx);
            account_dialog(
                &self.integrations.form,
                None,
                true,
                &self.integrations.focus.trap,
                &on_action,
            )
        })
    }

    pub(super) fn integrations_sections(
        &self,
        first_index: usize,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        self.integrations.backend.as_ref()?;
        (self.settings.tab() == Some(RepositorySettingsTab::Integrations)).then(|| {
            let on_action = Self::integration_handler(cx);
            let space_link = self
                .integrations
                .spaces
                .as_ref()
                .zip(self.space_path())
                .and_then(|(spaces, path)| SpacesView::link_group(spaces, path, cx));
            let trackers = tracker_group(
                &self.settings.tracker_rows(),
                first_index,
                &self.settings_handler(cx),
            );
            let remaining = self.leftover_credentials_pending();
            let openers = &self.integrations.focus.openers;
            v_flex()
                .child(tracker_connect(trackers, remaining, (openers, cx), &on_action))
                .child(account_connect([], (openers, cx), &on_action))
                .children(space_link)
        })
    }

    fn integration_action(&mut self, action: AccountAction, cx: &mut Context<Self>) {
        let form = &mut self.integrations.form;
        match action {
            AccountAction::SetMenu(menu) => form.set_menu(menu),
            AccountAction::PickKind(kind) => form.select_kind(kind),
            AccountAction::PickDeployment(deployment) => form.pick_deployment(deployment),
            AccountAction::PickTokenKind(kind) => form.pick_token_kind(kind),
            AccountAction::Close => form.close(),
            AccountAction::BindPrefixes => self.bind_prefixes(cx),
            AccountAction::ClearPrefixes => self.clear_prefixes(cx),
            AccountAction::Edit(field, text) => form.set_text(field, text),
            AccountAction::Submit => self.submit_integration(cx),
            AccountAction::SignIn(_)
            | AccountAction::PickTab(_)
            | AccountAction::CancelSignIn
            | AccountAction::OpenVerification
            | AccountAction::CopyCode
            | AccountAction::PickScope(_)
            | AccountAction::ConnectGitVane
            | AccountAction::CancelGitVane
            | AccountAction::DisconnectGitVane
            | AccountAction::OpenGitVaneVerification
            | AccountAction::CopyGitVaneCode => {}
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
                let tracker = tracker.clone();
                self.integrations.form.begin_edit(&tracker, self.settings.binding(connection_id));
                self.load_tracker_email(tracker, cx);
            }
            None => self.report_integrations_unavailable(copy::TRACKER_EDIT_FAILED, cx),
        }
    }

    fn load_tracker_email(&mut self, tracker: TrackerConnection, cx: &mut Context<Self>) {
        let Some(backend) = self.integrations.backend.clone() else {
            return;
        };
        let connection_id = tracker.connection_id.clone();
        self.spawn_tracked(
            None::<&'static str>,
            backend.tracker_email(tracker),
            cx,
            move |view, loaded, cx| {
                if let Err(error) = view.integrations.form.prefill_email(&connection_id, loaded) {
                    view.report_operation_error(copy::TRACKER_EMAIL_LOAD_FAILED, &error, cx);
                }
            },
        );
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
            (self.integrations.remaining.clone(), self.integrations.backend.clone())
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
