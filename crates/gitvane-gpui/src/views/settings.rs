use crate::element_ids;
use crate::messages::{
    MessageCentre, MessageKey, MessageKind, MessageSeverity, ToastAction, dismiss_group,
    guest_image_refused, live_detail, push_failure, push_note, push_severity,
};
use crate::molecules::content_layout as layout;
use crate::organisms::modal_around;
use crate::views::bind;
use texts::Caption;
use texts::Label;
mod accounts;
mod ai_help;
mod automatic_reviews;
mod companion;
mod danger;
mod engine;
mod layers;
mod model_providers;
mod repository_access;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::companion::PairingStage;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, Render, Role, ScrollHandle, SharedString,
    Subscription, Task, WeakEntity, Window, div,
};
use shared_errors::{Error, Result, SettingsEditRejection};
use shared_types::settings_id::{SettingChoice, SettingId};
use shared_types::settings_schema::{SettingCategory, SettingScope};
use shared_types::{AgentSettingsStatus, TrackerConnection};
use store::{SettingsCondition, SqlStore};
use tokio::sync::mpsc::unbounded_channel;
use workspace_runtime::repository_settings;
use workspace_runtime::settings_document::{
    ListEdit, SettingChange, SettingDisplay, SettingEdit, SettingValue, SettingsDocument,
    parse_derivation, save_edits,
};
use workspace_runtime::settings_watch::{SettingsEvent, SettingsWatch};
use workspace_runtime::signing_rows::{self, SigningKey, SigningRow};

use crate::atoms::{
    ActionHandler, SearchInput, back_action, control, input_field, press, secondary_button,
    section_title, tab_pill, text_action, typing_in_field,
};
use crate::copy;
use crate::element_ids::{
    GUEST_IMAGE_LICENCES_ID, KEY_ENTER, KEY_ESCAPE, KEY_TAB, SETTINGS_AGENT_SETUP_ID,
    SETTINGS_CLOSE_ID, SETTINGS_MANAGED_RETRY_ID, SETTINGS_OPEN_FILE_ID,
    SETTINGS_UNAVAILABLE_SELECTOR, SETTINGS_VIEW_SELECTOR, settings_scope_id,
};
use crate::jobs::{BackgroundJobs, JobTracking, spawn_tracked_with, track};
use crate::managed::{AgentStatuses, ManagedBackend};
use crate::model::{
    ConsequenceView, DeliveryState, EngineOutcome, GUEST_IMAGE_LICENCES_URL, LayerForm,
    ManagedCommand, ManagedPage, ManagedRow, ManagedState, ManagementConfirmation,
    RepositorySettingsModel, RepositoryTarget, ReviewSettingsAction, ReviewSettingsForm,
    SettingsDestination, SettingsModel, SettingsPage, SettingsState, SyntaxKind, SyntaxLanguage,
    agent_status_loading_rows, agent_status_rows, appearance_draft, category_group, delivery_rows,
    page_group, snapshot_usage_rows,
};
use crate::molecules::{
    DialogFocus, FocusTrap, ShortcutCommand, ShortcutHandler, SyntaxEditorHandlers,
    SyntaxEditorState, appearance_preview, empty_state, managed_row, muted_row, settings_group,
    settings_groups,
};
use crate::organisms::{
    BeginEditHandler, HoverPreviewHandler, SettingRowHandlers, SettingRowHost, SettingRowState,
    SettingsPageHeader, SettingsTreeHead, TypedEditHandler, confirmation_card, setting_block,
    setting_sections, settings_page, settings_shell, settings_tree, signing_effective_group,
    signing_row, skeleton_rows,
};
use crate::runtime::RuntimeFuture;
use crate::shortcuts::{Chord, Platform, Rebinding, ShortcutRegistry, TAB_OWNER_CONTEXT};
use crate::system_notifications;
use crate::theme;
use crate::views::{AppUpdates, SignInWindow, SpacesView};
use shared_types::durable::{KeyboardSettings, parse_syntax_color};
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotUsage;

pub(super) fn report_to(
    messages: &Entity<MessageCentre>,
    group: &'static str,
    kind: MessageKind,
    code: Option<String>,
    summary: impl Into<Caption>,
    detail: impl Into<Label>,
    cx: &mut App,
) {
    let summary: Caption = summary.into();
    let key = MessageKey { group: group.to_owned(), kind, code };
    messages.update(cx, |messages, cx| messages.push_keyed(key, summary, detail.into(), cx));
}

pub(super) fn report_settings_failure(
    messages: &Entity<MessageCentre>,
    group: &'static str,
    code: Option<String>,
    summary: impl Into<Caption>,
    detail: impl Into<Label>,
    cx: &mut App,
) {
    let summary: Caption = summary.into();
    report_to(messages, group, MessageKind::SettingsFailed, code, summary, detail, cx);
}

pub(super) fn report_page_failure(
    messages: &Entity<MessageCentre>,
    page: ManagedPage,
    error: &Error,
    cx: &mut App,
) {
    let code = Some(copy::page_label(page).to_owned());
    let (group, summary) = (element_ids::MANAGED_LOAD_GROUP, copy::MANAGED_LOAD_FAILED);
    report_settings_failure(messages, group, code, summary, error.to_string(), cx);
}

pub(super) fn report_row_failures(
    messages: &Entity<MessageCentre>,
    rows: &[ManagedRow],
    cx: &mut App,
) {
    let failing: Vec<&str> =
        rows.iter().filter(|row| row.failure.is_some()).map(|row| row.id.as_str()).collect();
    messages.update(cx, |messages, cx| {
        messages.dismiss_group_except(element_ids::MANAGED_LOAD_GROUP, &failing, cx)
    });
    for (row, (summary, detail)) in rows.iter().filter_map(|row| Some((row, row.failure.as_ref()?)))
    {
        report_settings_failure(
            messages,
            element_ids::MANAGED_LOAD_GROUP,
            Some(row.id.clone()),
            *summary,
            detail.clone(),
            cx,
        );
    }
}

fn load_state(
    store: &SqlStore,
    messages: &Entity<MessageCentre>,
    common: Option<&Path>,
    cx: &mut App,
) -> SettingsState {
    match SettingsDocument::load(store, common) {
        Ok(document) => {
            dismiss_group(messages, element_ids::SETTINGS_LOAD_GROUP, cx);
            SettingsState::Loaded(document)
        }
        Err(error) => {
            report_settings_failure(
                messages,
                element_ids::SETTINGS_LOAD_GROUP,
                None,
                copy::SETTINGS_LOAD_FAILED,
                error.to_string(),
                cx,
            );
            SettingsState::Unavailable
        }
    }
}

pub struct SettingsApplied;

impl EventEmitter<SettingsApplied> for SettingsView {}

pub struct ProviderAccountsChanged;

impl EventEmitter<ProviderAccountsChanged> for SettingsView {}

pub struct AiHelpSettingsChanged;

impl EventEmitter<AiHelpSettingsChanged> for SettingsView {}

pub struct AgentSetupRequested;

impl EventEmitter<AgentSetupRequested> for SettingsView {}

pub struct ForgeWizardRequested;

impl EventEmitter<ForgeWizardRequested> for SettingsView {}

enum SwitchOn {
    OwnReviews,
    ShareTotals(SettingEdit),
}

pub struct SettingsRepairAsked;

impl EventEmitter<SettingsRepairAsked> for SettingsView {}

struct SettingsRepair {
    path: PathBuf,
    scope: SettingScope,
    aside: PathBuf,
}

pub struct SettingsClosed;

impl EventEmitter<SettingsClosed> for SettingsView {}

pub struct SettingsView {
    store: Arc<SqlStore>,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    model: SettingsModel,
    focus: FocusHandle,
    editing: Option<(&'static str, String)>,
    previewing: Option<theme::AppearanceDraft>,
    hover_owner: Option<&'static str>,
    danger_confirming: bool,
    asked: Option<SwitchOn>,
    recording: Option<&'static str>,
    syntax_language: SyntaxLanguage,
    syntax_hex: Option<(SyntaxKind, String)>,
    focus_out: Option<Subscription>,
    ai_help_activation: Option<Subscription>,
    search: Option<SearchInput>,
    shortcuts: ShortcutRegistry,
    watch_task: Option<Task<()>>,
    watch: Option<SettingsWatch>,
    backend: Option<ManagedBackend>,
    updates: Option<Entity<AppUpdates>>,
    managed: Option<(ManagedPage, ManagedState)>,
    known_rows: Vec<(ManagedPage, Vec<ManagedRow>)>,
    access: RepositorySettingsModel,
    repository: Option<PathBuf>,
    open_repositories: Vec<PathBuf>,
    signing_generation: u64,
    outcome: Vec<ManagedRow>,
    agent_status: Option<AgentStatuses>,
    agent_status_loading: bool,
    delivery: Option<DeliveryState>,
    snapshot_usage: Option<PullRequestSnapshotUsage>,
    snapshot_usage_loading: bool,
    accounts: accounts::AccountsState,
    account_focus: DialogFocus,
    account_scroll: ScrollHandle,
    account_signing: bool,
    gitvane_focus: DialogFocus,
    question_focus: DialogFocus,
    repair: Option<SettingsRepair>,
    companion_focus: DialogFocus,
    companion: companion::CompanionState,
    model_focus: DialogFocus,
    layer_focus: DialogFocus,
    sign_in: Entity<SignInWindow>,
    engine: engine::EngineState,
    layers: LayerForm,
    models: model_providers::ModelProvidersState,
    ai_help: ai_help::AiHelpState,
    spaces: Option<Entity<SpacesView>>,
    review_defaults: ReviewSettingsForm,
}

impl SettingsView {
    pub fn sign_in_window(&self) -> Entity<SignInWindow> {
        self.sign_in.clone()
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        if let Some(search) = &self.search {
            search.focus(window, cx);
        }
    }

    pub fn new(
        store: Arc<SqlStore>,
        messages: Entity<MessageCentre>,
        jobs: Entity<BackgroundJobs>,
        target: RepositoryTarget,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = load_state(&store, &messages, target.common(), cx);
        let sign_in = cx.new(SignInWindow::new);
        cx.subscribe(&sign_in, |view: &mut Self, _, command: &ManagedCommand, cx| {
            view.run_managed(command.clone(), cx)
        })
        .detach();
        let mut view = Self {
            store,
            messages,
            jobs,
            model: SettingsModel::new(state, target),
            focus: cx.focus_handle(),
            editing: None,
            previewing: None,
            hover_owner: None,
            danger_confirming: false,
            asked: None,
            recording: None,
            syntax_language: theme::DEFAULT_SYNTAX_LANGUAGE,
            syntax_hex: None,
            focus_out: None,
            ai_help_activation: None,
            search: None,
            shortcuts: ShortcutRegistry::defaults(Platform::current()),
            watch_task: None,
            watch: None,
            backend: None,
            updates: None,
            managed: None,
            known_rows: Vec::new(),
            access: Default::default(),
            repository: None,
            open_repositories: Vec::new(),
            signing_generation: 0,
            outcome: Vec::new(),
            agent_status: None,
            agent_status_loading: false,
            snapshot_usage: None,
            snapshot_usage_loading: false,
            delivery: None,
            accounts: accounts::AccountsState::default(),
            account_focus: DialogFocus::new(cx),
            account_scroll: ScrollHandle::new(),
            account_signing: false,
            gitvane_focus: DialogFocus::new(cx),
            question_focus: DialogFocus::new(cx),
            repair: None,
            companion_focus: DialogFocus::new(cx),
            companion: companion::CompanionState::default(),
            model_focus: DialogFocus::new(cx),
            layer_focus: DialogFocus::new(cx),
            sign_in,
            engine: engine::EngineState::default(),
            layers: LayerForm::default(),
            models: model_providers::ModelProvidersState::default(),
            ai_help: ai_help::AiHelpState::default(),
            spaces: None,
            review_defaults: ReviewSettingsForm::default(),
        };
        view.refresh_shortcuts(cx);
        view.start_watch(cx);
        view
    }

    pub fn attach_managed(&mut self, backend: ManagedBackend, cx: &mut Context<Self>) {
        self.backend = Some(backend);
        self.load_agent_status(cx);
        self.load_snapshot_usage(cx);
        self.load_delivery(cx);
        self.load_review_defaults(cx);
    }

    pub fn attach_spaces(&mut self, spaces: Entity<SpacesView>, cx: &mut Context<Self>) {
        cx.observe(&spaces, |_, _, cx| cx.notify()).detach();
        self.spaces = Some(spaces);
    }

    fn load_signing(&mut self, cx: &mut Context<Self>) {
        let repository = self.repository.clone();
        self.signing_generation += 1;
        let generation = self.signing_generation;
        let store = self.store.clone();
        let loading = cx.background_spawn(async move {
            let rows = signing_rows::load(repository.as_deref())?;
            Ok::<_, Error>((rows, signing_rows::noreply_addresses(&store).await?))
        });
        self.spawn_tracked(copy::JOB_LOADING_SIGNING, loading, cx, move |view, outcome, cx| {
            if view.signing_generation != generation {
                return;
            }
            match outcome {
                Ok((rows, addresses)) => {
                    dismiss_group(&view.messages, element_ids::SIGNING_LOAD_GROUP, cx);
                    view.model.signing = rows;
                    view.model.noreply_addresses = addresses;
                }
                Err(error) => report_settings_failure(
                    &view.messages,
                    element_ids::SIGNING_LOAD_GROUP,
                    None,
                    copy::SIGNING_LOAD_FAILED,
                    error.to_string(),
                    cx,
                ),
            }
        });
    }

    pub fn agent_status(&self) -> Option<&AgentSettingsStatus> {
        let statuses = self.agent_status.as_ref()?;
        match self.model.scope() {
            SettingScope::Global => Some(&statuses.everywhere),
            SettingScope::Repository => statuses
                .repository
                .as_ref()
                .filter(|(common, _)| self.model.common() == Some(common.as_path()))
                .map(|(_, status)| status),
        }
    }

    fn agent_status_missing(&self) -> bool {
        self.agent_status().is_none()
            && (self.agent_status.is_none() || self.model.common().is_some())
    }

    pub fn managed_page(&self) -> Option<ManagedPage> {
        self.managed.as_ref().map(|(page, _)| *page)
    }

    pub fn managed_state(&self) -> Option<&ManagedState> {
        self.managed.as_ref().map(|(_, state)| state)
    }

    pub fn set_repository(&mut self, repository: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.repository == repository {
            return;
        }
        self.repository = repository;
        if self.accounts.form.editing().is_some() {
            self.accounts.form.close();
        }
        self.outcome.clear();
        self.clear_dialogs();
        self.load_signing(cx);
        if self.managed_page() == Some(ManagedPage::EngineRemotes) {
            self.managed = Some((ManagedPage::EngineRemotes, ManagedState::Loading));
            self.load_managed(ManagedPage::EngineRemotes, cx);
        }
        cx.notify();
    }

    pub fn set_open_repositories(&mut self, repositories: Vec<PathBuf>) {
        self.open_repositories = repositories;
    }

    pub fn open_at(&mut self, destination: SettingsDestination, cx: &mut Context<Self>) {
        self.load_signing(cx);
        match destination {
            SettingsDestination::Global => self.set_scope(SettingScope::Global, cx),
            SettingsDestination::Repository => self.set_scope(SettingScope::Repository, cx),
            SettingsDestination::Category(category) => self.select(category, cx),
            SettingsDestination::Managed(page) => self.select_managed(page, cx),
        }
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.commit_editing(cx);
        self.accounts.form.drop_secrets();
        self.clear_dialogs();
    }

    fn clear_dialogs(&mut self) {
        self.companion.close();
        self.layers.close();
        self.clear_question();
    }

    fn clear_question(&mut self) {
        self.repair = None;
        self.asked = None;
        self.accounts.clear_tracker_removal();
        self.engine.clear_revoke();
        self.access.cancel_revoke();
    }

    fn cancel_question(&mut self, cx: &mut Context<Self>) {
        self.clear_question();
        cx.notify();
    }

    fn question_card(
        text: &ManagementConfirmation,
        confirm: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> Div {
        let (confirm_entity, cancel_entity) = (cx.entity(), cx.entity());
        confirmation_card(
            text,
            &ConsequenceView::none(),
            Box::new(move |_, _, cx| confirm_entity.update(cx, confirm)),
            Box::new(move |_, _, cx| cancel_entity.update(cx, |view, cx| view.cancel_question(cx))),
        )
    }

    fn question_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let question = match (&self.repair, self.managed_page()) {
            (Some(repair), _) => Some(self.repair_question(repair, cx)),
            (None, Some(ManagedPage::GitAccounts)) => self.tracker_removal_question(cx),
            (None, Some(ManagedPage::RepositoryAccess)) => self.repository_access_question(cx),
            (
                None,
                Some(ManagedPage::EngineRemotes | ManagedPage::Companion | ManagedPage::AiHelp),
            ) => self.revoke_question(cx),
            (None, None) => self.switch_question(cx),
            _ => None,
        };
        self.question_focus.follow_inside(question.is_some(), window, cx);
        let entity = cx.entity();
        question.map(|card| {
            modal_around(
                card.trap_focus(&self.question_focus.trap).on_escape(move |_, _, cx| {
                    entity.update(cx, |view, cx| view.cancel_question(cx))
                }),
            )
            .show()
        })
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.leave(cx);
        cx.emit(SettingsClosed);
    }

    fn load_agent_status(&mut self, cx: &mut Context<Self>) {
        let common = self.model.common().map(Path::to_path_buf);
        self.load_optional(
            (
                copy::JOB_LOADING_AGENT_STATUS,
                element_ids::AGENT_STATUS_LOAD_GROUP,
                copy::AGENT_STATUS_LOAD_FAILED,
            ),
            |backend| backend.agent_status(common),
            |view| (&mut view.agent_status_loading, &mut view.agent_status),
            cx,
        );
    }

    fn load_snapshot_usage(&mut self, cx: &mut Context<Self>) {
        if self.model.page().selected != Some(SettingCategory::Performance) {
            return;
        }
        self.load_optional(
            (
                copy::JOB_LOADING_SNAPSHOT_USAGE,
                element_ids::SNAPSHOT_USAGE_LOAD_GROUP,
                copy::SNAPSHOT_USAGE_LOAD_FAILED,
            ),
            ManagedBackend::snapshot_usage,
            |view| (&mut view.snapshot_usage_loading, &mut view.snapshot_usage),
            cx,
        );
    }

    fn refresh_delivery(&self, cx: &mut Context<Self>) {
        let view = cx.entity();
        cx.defer(move |cx| view.update(cx, |view, cx| view.load_delivery(cx)));
    }

    fn load_delivery(&mut self, cx: &mut Context<Self>) {
        if self.model.page().selected != Some(SettingCategory::Notifications) {
            return;
        }
        let SettingsState::Loaded(document) = self.model.state() else {
            return;
        };
        let settings = match document.app_settings() {
            Ok(settings) => settings,
            Err(error) => {
                let detail = live_detail(&error);
                push_note(&self.messages, copy::NOTIFICATION_SOURCE_FAILED, detail, cx);
                return;
            }
        };
        if !settings.notifications.any_enabled() {
            self.delivery = Some(DeliveryState::Off);
            cx.notify();
            return;
        }
        if self.delivery == Some(DeliveryState::Checking) {
            return;
        }
        self.delivery = Some(DeliveryState::Checking);
        cx.notify();
        let checking = system_notifications::check(cx);
        cx.spawn(async move |this, cx| {
            let answer = checking.await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.delivery == Some(DeliveryState::Checking) {
                        view.delivery = Some(DeliveryState::Answered(answer));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn delivery_group(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.model.page().selected != Some(SettingCategory::Notifications) {
            return None;
        }
        self.delivery.map(|state| {
            settings_group(
                copy::NOTIFICATION_DELIVERY_GROUP,
                None,
                Self::managed_rows(&delivery_rows(state), &[], cx),
            )
        })
    }

    fn load_optional<T: 'static>(
        &mut self,
        (label, group, failure): (::texts::Text, &'static str, ::texts::Text),
        load: impl FnOnce(&ManagedBackend) -> RuntimeFuture<T>,
        state: fn(&mut Self) -> (&mut bool, &mut Option<T>),
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let (loading, _) = state(self);
        if *loading {
            return;
        }
        *loading = true;
        let loading = load(&backend);
        self.spawn_tracked(label, loading, cx, move |view, outcome, cx| {
            *state(view).0 = false;
            match outcome {
                Ok(value) => {
                    dismiss_group(&view.messages, group, cx);
                    *state(view).1 = Some(value);
                    if view.agent_status_missing() {
                        view.load_agent_status(cx);
                    }
                }
                Err(error) => report_settings_failure(
                    &view.messages,
                    group,
                    None,
                    failure,
                    error.to_string(),
                    cx,
                ),
            }
        });
    }

    pub fn select_managed(&mut self, page: ManagedPage, cx: &mut Context<Self>) {
        if self.backend.is_none() {
            return;
        }
        self.outcome.clear();
        self.accounts.form.drop_secrets();
        self.clear_dialogs();
        self.managed = Some((page, self.entry_state(page)));
        self.clear_editing(cx);
        if page == ManagedPage::ModelProviders {
            gitvane_core::model_providers::forget_sign_ins();
        }
        self.load_managed(page, cx);
        self.restart_model_refresh(cx);
        cx.notify();
    }

    fn known(&self, page: ManagedPage) -> Option<&Vec<ManagedRow>> {
        self.known_rows.iter().find(|(known, _)| *known == page).map(|(_, rows)| rows)
    }

    fn keep_known(&mut self, page: ManagedPage, rows: &[ManagedRow]) {
        if matches!(page, ManagedPage::GuestImage | ManagedPage::UserLayers) {
            self.known_rows.retain(|(known, _)| *known != page);
            self.known_rows.push((page, rows.to_vec()));
        }
    }

    fn entry_state(&self, page: ManagedPage) -> ManagedState {
        match self.known(page) {
            Some(rows) => ManagedState::Loaded(rows.clone()),
            None => ManagedState::Loading,
        }
    }

    pub fn reload_accounts(&mut self, cx: &mut Context<Self>) {
        if self.managed_page() == Some(ManagedPage::GitAccounts) {
            self.load_managed(ManagedPage::GitAccounts, cx);
        }
    }

    fn load_managed(&mut self, page: ManagedPage, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if page == ManagedPage::GitAccounts {
            self.refresh_gitvane(cx);
        }
        if page == ManagedPage::AiHelp {
            self.refresh_ai_help(cx);
        }
        if page == ManagedPage::RepositoryAccess {
            self.load_repository_access(cx);
        }
        if page == ManagedPage::TeamSpace
            && let Some(spaces) = &self.spaces
        {
            spaces.update(cx, |spaces, cx| spaces.reload(cx));
        }
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        let loading = backend.load(page, self.repository.as_deref(), self.model.scope());
        let trackers = (page == ManagedPage::GitAccounts).then(|| backend.load_trackers());
        let recorded = (page == ManagedPage::GuestImage && self.known(page).is_none())
            .then(|| backend.load_recorded_layers());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Some(recorded) = recorded {
                let stored = recorded.await;
                let Some(view) = this.upgrade() else {
                    return;
                };
                view.update(cx, |view, cx| view.show_recorded_rows(page, stored, cx));
            }
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_MANAGED, loading, cx).await;
            let tracker_outcome = match trackers {
                Some(listing) => {
                    Some(track(&jobs, &messages, copy::JOB_LOADING_TRACKERS, listing, cx).await)
                }
                None => None,
            };
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| match outcome {
                Ok(rows) => {
                    view.show_managed_rows(page, rows, cx);
                    match tracker_outcome {
                        Some(Ok(tracker_rows)) => {
                            if let Some((shown, ManagedState::Loaded(rows))) = &mut view.managed
                                && *shown == page
                            {
                                rows.extend(tracker_rows);
                            }
                        }
                        Some(Err(error)) if view.managed_page() == Some(page) => {
                            report_settings_failure(
                                &view.messages,
                                element_ids::MANAGED_LOAD_GROUP,
                                Some(copy::TRACKERS_LOAD_FAILED.to_owned()),
                                copy::TRACKERS_LOAD_FAILED,
                                error.to_string(),
                                cx,
                            )
                        }
                        Some(Err(_)) | None => {}
                    }
                }
                Err(error) => {
                    if view.managed_page() == Some(page) && view.known(page).is_none() {
                        view.managed = Some((page, ManagedState::Failed));
                    }
                    cx.notify();
                    if let Some(Err(tracker_error)) = tracker_outcome
                        && view.managed_page() == Some(page)
                    {
                        report_settings_failure(
                            &view.messages,
                            element_ids::MANAGED_LOAD_GROUP,
                            Some(copy::TRACKERS_LOAD_FAILED.to_owned()),
                            copy::TRACKERS_LOAD_FAILED,
                            tracker_error.to_string(),
                            cx,
                        );
                    }
                    report_page_failure(&view.messages, page, &error, cx)
                }
            });
        })
        .detach();
    }

    fn show_recorded_rows(
        &mut self,
        page: ManagedPage,
        stored: shared_errors::Result<Vec<ManagedRow>>,
        cx: &mut Context<Self>,
    ) {
        match stored {
            Ok(rows) if self.managed_page() == Some(page) && self.known(page).is_none() => {
                self.managed = Some((page, ManagedState::Loaded(rows)));
                cx.notify();
            }
            Ok(_) => {}
            Err(error) => report_page_failure(&self.messages, page, &error, cx),
        }
    }

    fn show_managed_rows(
        &mut self,
        page: ManagedPage,
        rows: Vec<ManagedRow>,
        cx: &mut Context<Self>,
    ) {
        report_row_failures(&self.messages, &rows, cx);
        self.keep_known(page, &rows);
        if self.managed_page() == Some(page) {
            self.managed = Some((page, ManagedState::Loaded(rows)));
            self.close_removed_phone(cx);
        }
        cx.notify();
    }

    fn load_tracker_email(&mut self, tracker: TrackerConnection, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let messages = self.messages.clone();
        let connection_id = tracker.connection_id.clone();
        spawn_tracked_with(
            self.jobs.clone(),
            messages.clone(),
            None,
            JobTracking::finished(),
            backend.tracker_email(tracker),
            cx,
            move |view, loaded, cx| {
                if let Err(error) = view.accounts.prefill_tracker_email(&connection_id, loaded) {
                    report_settings_failure(
                        &messages,
                        element_ids::MANAGED_LOAD_GROUP,
                        Some(connection_id),
                        copy::TRACKER_EMAIL_LOAD_FAILED,
                        error.to_string(),
                        cx,
                    );
                }
            },
        );
    }

    pub fn run_managed(&mut self, command: ManagedCommand, cx: &mut Context<Self>) {
        match &command {
            ManagedCommand::BeginRemoveTracker(tracker) => {
                self.accounts.begin_tracker_removal(tracker.clone());
            }
            ManagedCommand::BeginEditTracker(tracker) => {
                self.accounts.begin_tracker_edit(tracker);
                self.load_tracker_email(tracker.clone(), cx);
            }
            ManagedCommand::BeginRevokeConsent { key, destination } => {
                self.engine.begin_revoke(
                    ManagementConfirmation::revoke_consent(destination.clone()),
                    ManagedCommand::RevokeConsent(key.clone()),
                );
            }
            ManagedCommand::BeginRevokeCompanion { device, name } => {
                self.engine.begin_revoke(
                    ManagementConfirmation::revoke_companion(name.clone()),
                    ManagedCommand::RevokeCompanion(device.clone()),
                );
            }
            ManagedCommand::ManageCompanion(device) => self.manage_phone(device, cx),
            ManagedCommand::ShowCompanionPairing(stage) => {
                self.open_pairing_dialog(Some(stage.as_ref()), cx)
            }
            ManagedCommand::ShowCompanionDetails(_) => {
                self.companion.show(companion::CompanionDialog::Details)
            }
            ManagedCommand::PairCompanion => {
                self.companion.show(companion::CompanionDialog::Pairing {
                    view: companion::PairingView::Scan { code: None },
                    remaining: None,
                });
                return self.execute_managed(command, cx);
            }
            ManagedCommand::SettleCompanion { .. } | ManagedCommand::RevokeCompanion(_) => {
                self.companion.close();
                return self.execute_managed(command, cx);
            }
            ManagedCommand::SetModelMenu(row) => self.models.menu = row.clone(),
            _ => return self.execute_managed(command, cx),
        }
        cx.notify();
    }

    fn execute_managed(&mut self, command: ManagedCommand, cx: &mut Context<Self>) {
        if self.models.busy.blocks(&command) || self.run_model_view_command(&command, cx) {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.models.busy.begin(&command);
        self.models.menu = None;
        let (job, running) =
            (command.job(), backend.run(command.clone(), self.repository.as_deref()));
        self.spawn_tracked(job, running, cx, move |view, outcome, cx| {
            match view.report_answers_kept(outcome, cx) {
                Ok(engine) => {
                    view.models.busy.end(&command);
                    dismiss_group(&view.messages, element_ids::MANAGED_MUTATION_GROUP, cx);
                    if let Some(engine) = engine {
                        view.show_engine_outcome(engine, cx);
                    }
                    if let ManagedCommand::RemoveLeftoverCredentials(_) = &command {
                        view.accounts.remaining = None;
                    }
                    if let ManagedCommand::SetAiHelpSettings(settings) = &command {
                        view.ai_help_saved(settings);
                        cx.emit(AiHelpSettingsChanged);
                    }
                    if command.changes_provider_accounts() {
                        cx.emit(ProviderAccountsChanged);
                    }
                    if command == ManagedCommand::PairCompanion {
                        view.follow_companion_pairing(cx);
                    }
                    if command.builds_layer() {
                        view.layers.clear();
                    }
                    if let Some(page) = view.managed_page() {
                        view.load_managed(page, cx);
                    }
                }
                Err(error) => {
                    view.models.busy.end(&command);
                    if command == ManagedCommand::PairCompanion {
                        view.close_unopened_pairing();
                    }
                    if matches!(error, Error::ModelKeyRemovalFailed) || guest_image_refused(&error)
                    {
                        view.offer_again(command, &error, cx);
                        return;
                    }
                    report_settings_failure(
                        &view.messages,
                        element_ids::MANAGED_MUTATION_GROUP,
                        Some(command.failure(&error).to_owned()),
                        command.failure(&error),
                        error.to_string(),
                        cx,
                    );
                    if matches!(error, Error::ModelKeyRefused { .. }) {
                        view.reload_models(cx);
                    }
                    if command.changes_companion()
                        && view.managed_page() == Some(ManagedPage::Companion)
                    {
                        view.load_managed(ManagedPage::Companion, cx);
                    }
                }
            }
        });
    }

    fn report_answers_kept(
        &self,
        outcome: Result<Option<EngineOutcome>>,
        cx: &mut Context<Self>,
    ) -> Result<Option<EngineOutcome>> {
        match outcome {
            Err(error @ Error::ExplainAnswersKept { .. }) => {
                push_failure(&self.messages, copy::AI_HELP_ANSWERS_KEPT, &error, cx);
                Ok(None)
            }
            outcome => outcome,
        }
    }

    fn offer_again(&mut self, command: ManagedCommand, error: &Error, cx: &mut Context<Self>) {
        let summary = command.failure(error);
        let view = cx.weak_entity();
        let again = ToastAction::new(copy::COMMON_RETRY, move |_, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.run_managed(command.clone(), cx));
            }
        });
        self.messages.update(cx, |messages, cx| {
            messages.push_error_with_action(summary, error, Some(again), cx)
        });
    }

    fn follow_companion_pairing(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let followed = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut seen = None;
            loop {
                let next = backend.next_companion_pairing(seen).await;
                let Some(view) = this.upgrade() else {
                    return;
                };
                seen = view.update(cx, |view, cx| view.show_companion_pairing(next, cx));
                if seen.is_none() {
                    return;
                }
            }
        });
        self.engine.follow_pairing(followed);
    }

    fn show_companion_pairing(
        &mut self,
        next: Result<Option<PairingStage>>,
        cx: &mut Context<Self>,
    ) -> Option<PairingStage> {
        let shown = self.managed_page() == Some(ManagedPage::Companion);
        if shown {
            self.load_managed(ManagedPage::Companion, cx);
        }
        match next {
            Ok(stage) => {
                self.sync_pairing_dialog(stage.as_ref(), cx);
                if let Some(PairingStage::Confirm(phone)) = &stage
                    && !(shown && self.open_waiting_phone(phone, cx))
                {
                    let phone = copy::companion_subject(&phone.name, &phone.fingerprint);
                    push_severity(
                        &self.messages,
                        MessageSeverity::Info,
                        copy::COMPANION_CONFIRM_TITLE,
                        Some(phone),
                        None,
                        cx,
                    );
                }
                stage
            }
            Err(error) => {
                report_page_failure(&self.messages, ManagedPage::Companion, &error, cx);
                None
            }
        }
    }

    fn show_engine_outcome(&mut self, engine: EngineOutcome, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            if let Some(warning) = engine.warning {
                messages.push_severity(
                    MessageSeverity::Warning,
                    copy::CREDENTIAL_WARNING,
                    Some(warning),
                    None,
                    cx,
                );
            }
            messages.push_lines(
                engine.report.tone,
                engine.report.summary,
                &engine.report.details,
                cx,
            )
        });
        self.outcome = engine.rows;
    }

    pub fn model(&self) -> &SettingsModel {
        &self.model
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub fn set_target(&mut self, target: RepositoryTarget, cx: &mut Context<Self>) {
        if self.model.target() == &target {
            return self.clear_editing(cx);
        }
        if target != RepositoryTarget::Unresolved {
            dismiss_group(&self.messages, element_ids::SETTINGS_TARGET_GROUP, cx);
        }
        let state = load_state(&self.store, &self.messages, target.common(), cx);
        self.model.replace(state, target);
        self.clear_editing(cx);
        self.refresh_shortcuts(cx);
        self.start_watch(cx);
        self.load_agent_status(cx);
        cx.notify();
    }

    pub fn target_unresolved(
        &mut self,
        repository: Option<&Path>,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        self.set_target(RepositoryTarget::Unresolved, cx);
        let code = match repository {
            Some(path) => format!("{}:{}", path.display(), error.code()),
            None => error.code().to_owned(),
        };
        report_settings_failure(
            &self.messages,
            element_ids::SETTINGS_TARGET_GROUP,
            Some(code),
            copy::SETTINGS_REPOSITORY_UNAVAILABLE,
            error.to_string(),
            cx,
        );
    }

    fn report(
        &self,
        code: Option<String>,
        summary: ::texts::Text,
        detail: String,
        cx: &mut Context<Self>,
    ) {
        report_settings_failure(
            &self.messages,
            copy::SETTINGS_GROUP.as_str(),
            code,
            summary,
            detail,
            cx,
        );
    }

    fn clear_report(&self, code: &str, cx: &mut Context<Self>) {
        let key = MessageKey {
            group: copy::SETTINGS_GROUP.to_owned(),
            kind: MessageKind::SettingsFailed,
            code: Some(code.to_owned()),
        };
        self.messages.update(cx, |messages, cx| messages.dismiss_key(&key, cx));
    }

    fn start_watch(&mut self, cx: &mut Context<Self>) {
        self.watch_task = None;
        if let Some(watch) = self.watch.take()
            && let Err(error) = watch.stop()
        {
            self.report(None, copy::SETTINGS_WATCH_FAILED, error.to_string(), cx);
        }
        let (sender, mut events) = unbounded_channel();
        let started = SettingsWatch::start(
            Arc::clone(&self.store),
            self.model.common().map(Path::to_path_buf),
            move |event| {
                if let Err(error) = sender.send(event) {
                    tracing::warn!(%error, "the settings event receiver closed");
                }
            },
        );
        match started {
            Ok(watch) => self.watch = Some(watch),
            Err(error) => {
                self.report(None, copy::SETTINGS_WATCH_FAILED, error.to_string(), cx);
                return;
            }
        }
        self.watch_task = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(event) = events.recv().await {
                let Some(view) = this.upgrade() else {
                    return;
                };
                view.update(cx, |view, cx| view.apply_event(event, cx));
            }
        }));
    }

    pub fn apply_event(&mut self, event: SettingsEvent, cx: &mut Context<Self>) {
        match event {
            SettingsEvent::Changed(scope) => {
                dismiss_group(&self.messages, copy::invalid_group(scope), cx);
                self.reload(cx);
                self.settings_applied(cx);
            }
            SettingsEvent::Invalid { path, line, reason } => {
                let file = copy::home_relative(&path);
                let detail = format!("{file}: {reason}");
                let scope = match self.scope_of(&path) {
                    Ok(Some(scope)) => scope,
                    Ok(None) => {
                        if self.model.common().is_some() {
                            self.report(
                                Some(path.display().to_string()),
                                copy::SETTINGS_EVENT_UNRESOLVED,
                                detail,
                                cx,
                            );
                        }
                        return;
                    }
                    Err(error) => {
                        self.report(
                            Some(path.display().to_string()),
                            copy::SETTINGS_EVENT_UNRESOLVED,
                            error.to_string(),
                            cx,
                        );
                        return;
                    }
                };
                let key = MessageKey {
                    group: copy::invalid_group(scope).to_owned(),
                    kind: MessageKind::SettingsInvalid,
                    code: Some(path.display().to_string()),
                };
                let condition = store::settings_condition(&path, scope);
                let note = match condition {
                    SettingsCondition::Usable => reason,
                    _ => copy::settings_file_sentence(&file, line, &reason),
                };
                let action = match condition {
                    SettingsCondition::Damaged => Some(self.start_defaults_action(path, scope, cx)),
                    SettingsCondition::Unknown => {
                        Some(ToastAction::new(copy::SETTINGS_SHOW_FILE, move |_, cx| {
                            cx.reveal_path(&path)
                        }))
                    }
                    _ => None,
                };
                self.messages.update(cx, |messages, cx| {
                    let summary = copy::SETTINGS_INVALID;
                    messages.push_keyed_noted(key, summary, &note, &detail, action, cx)
                });
            }
        }
    }

    fn start_defaults_action(
        &self,
        path: PathBuf,
        scope: SettingScope,
        cx: &Context<Self>,
    ) -> ToastAction {
        let view = cx.weak_entity();
        let messages = self.messages.clone();
        ToastAction::new(copy::SETTINGS_START_DEFAULTS, move |_, cx| {
            let path = path.clone();
            if view.update(cx, |view, cx| view.ask_default_settings(path, scope, cx)).is_err() {
                push_note(&messages, copy::COMMON_THE_SETTING_COULD_NOT_BE_SAVED, None, cx);
            }
        })
    }

    fn ask_default_settings(&mut self, path: PathBuf, scope: SettingScope, cx: &mut Context<Self>) {
        let aside = store::settings_aside_path(&path);
        self.repair = Some(SettingsRepair { path, scope, aside });
        cx.emit(SettingsRepairAsked);
        cx.notify();
    }

    fn start_default_settings(&mut self, cx: &mut Context<Self>) {
        let Some(SettingsRepair { path, scope, aside }) = self.repair.take() else {
            return;
        };
        match store::start_default_settings(&path, scope, &aside) {
            Ok(()) => self.apply_event(SettingsEvent::Changed(scope), cx),
            Err(error) => {
                let code = Some(path.display().to_string());
                self.report(
                    code,
                    copy::COMMON_THE_SETTING_COULD_NOT_BE_SAVED,
                    error.to_string(),
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn repair_question(&self, repair: &SettingsRepair, cx: &mut Context<Self>) -> Div {
        Self::question_card(
            &ManagementConfirmation::start_default_settings(
                repair.scope,
                copy::settings_kept_as(&repair.aside),
            ),
            Self::start_default_settings,
            cx,
        )
    }

    fn switch_question(&self, cx: &mut Context<Self>) -> Option<Div> {
        let text = match self.asked.as_ref()? {
            SwitchOn::OwnReviews => self.review_defaults.own_check_question()?,
            SwitchOn::ShareTotals(_) => ManagementConfirmation::share_weekly_totals(
                &copy::setting_copy(SettingId::ShareWeeklyTotals).label,
            ),
        };
        Some(Self::question_card(&text, Self::switch_on, cx))
    }

    fn switch_on(&mut self, cx: &mut Context<Self>) {
        match self.asked.take() {
            Some(SwitchOn::OwnReviews) => {
                self.review_default_action(ReviewSettingsAction::CheckOwn(true), cx)
            }
            Some(SwitchOn::ShareTotals(edit)) => self.apply_edit(edit, cx),
            None => {}
        }
        cx.notify();
    }

    pub fn offer_limit_switch(&mut self, cx: &mut Context<Self>) {
        let SettingsState::Loaded(document) = self.model.state() else {
            return;
        };
        match document.app_settings() {
            Ok(settings) if settings.agents.continue_with_other_account_at_limit => {}
            Ok(_) => self.push_limit_offer(cx),
            Err(error) => self.report(None, copy::SETTINGS_LOAD_FAILED, error.to_string(), cx),
        }
    }

    fn push_limit_offer(&mut self, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let turn_on = ToastAction::new(copy::COMMON_TURN_ON, move |_, cx| {
            if let Err(error) = view.update(cx, |view, cx| view.turn_on_limit_switch(cx)) {
                tracing::warn!(%error, "the settings view is gone");
            }
        });
        let key = MessageKey::bare(element_ids::LIMIT_GROUP, MessageKind::AgentRunFailed);
        self.messages.update(cx, |messages, cx| {
            messages.push_keyed_with_action(key, copy::LIMIT_REACHED, None, turn_on, cx)
        });
    }

    fn turn_on_limit_switch(&mut self, cx: &mut Context<Self>) {
        let key = SettingId::ContinueWithOtherAccountAtLimit.key();
        let change = SettingChange::Set(SettingValue::Toggle(true));
        self.apply_edits(vec![SettingEdit { key, change }], key, SettingScope::Global, cx);
        dismiss_group(&self.messages, element_ids::LIMIT_GROUP, cx);
    }

    fn request_edit(&mut self, edit: SettingEdit, cx: &mut Context<Self>) {
        let turns_on = matches!(edit.change, SettingChange::Set(SettingValue::Toggle(true)));
        if turns_on && edit.key == SettingId::ShareWeeklyTotals.key() {
            self.asked = Some(SwitchOn::ShareTotals(edit));
            cx.notify();
        } else {
            self.apply_edit(edit, cx);
        }
    }

    fn scope_of(&self, path: &Path) -> Result<Option<SettingScope>> {
        if self.settings_file(SettingScope::Global)? == path {
            return Ok(Some(SettingScope::Global));
        }
        match self.model.common() {
            None => Ok(None),
            Some(_) => Ok((self.settings_file(SettingScope::Repository)? == path)
                .then_some(SettingScope::Repository)),
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let state = load_state(&self.store, &self.messages, self.model.common(), cx);
        self.model.reload(state);
        self.refresh_shortcuts(cx);
        cx.notify();
    }

    fn apply_signing(&mut self, key: SigningKey, change: SettingChange, cx: &mut Context<Self>) {
        let repository = match self.model.scope() {
            SettingScope::Global => None,
            SettingScope::Repository => self.repository.clone(),
        };
        let write = cx.background_spawn(async move {
            match change {
                SettingChange::Set(value) => {
                    signing_rows::write_commit_setting(key, value, repository.as_deref())
                }
                SettingChange::Ecosystems(_)
                | SettingChange::Derivations(_)
                | SettingChange::Binding(_)
                | SettingChange::Reset => Err(Error::SettingsEdit {
                    key: key.config_key(),
                    reason: SettingsEditRejection::ValueKindMismatch,
                }),
            }
        });
        self.spawn_tracked(copy::JOB_SAVING_SETTING, write, cx, move |view, outcome, cx| {
            match outcome {
                Ok(()) => {
                    view.clear_report(key.config_key(), cx);
                    view.load_signing(cx)
                }
                Err(error) => view.report(
                    Some(key.config_key().to_owned()),
                    copy::COMMON_THE_SETTING_COULD_NOT_BE_SAVED,
                    error.to_string(),
                    cx,
                ),
            }
        });
    }

    pub fn apply_edit(&mut self, edit: SettingEdit, cx: &mut Context<Self>) {
        if let Some(key) = SigningKey::from_config_key(edit.key) {
            self.apply_signing(key, edit.change, cx);
            return;
        }
        let key = edit.key;
        let scope = self.model.scope();
        self.apply_edits(vec![edit], key, scope, cx);
    }

    fn apply_edits(
        &mut self,
        edits: Vec<SettingEdit>,
        report_key: &'static str,
        scope: SettingScope,
        cx: &mut Context<Self>,
    ) {
        let store = Arc::clone(&self.store);
        let common = self.model.common().map(Path::to_path_buf);
        let write =
            cx.background_spawn(async move { save_edits(&store, common.as_deref(), scope, edits) });
        self.spawn_tracked(copy::JOB_SAVING_SETTING, write, cx, move |view, outcome, cx| {
            match outcome {
                Ok(()) => view.clear_report(report_key, cx),
                Err(error) => {
                    view.report(
                        Some(report_key.to_owned()),
                        copy::COMMON_THE_SETTING_COULD_NOT_BE_SAVED,
                        error.to_string(),
                        cx,
                    );
                    view.settings_applied(cx);
                }
            }
        });
    }

    fn reject(&self, key: &'static str, reason: SettingsEditRejection, cx: &mut Context<Self>) {
        self.report(
            Some(key.to_owned()),
            copy::COMMON_THE_SETTING_COULD_NOT_BE_SAVED,
            Error::SettingsEdit { key, reason }.to_string(),
            cx,
        );
    }

    fn refresh_shortcuts(&mut self, cx: &mut Context<Self>) {
        if matches!(self.model.state(), SettingsState::Unavailable) {
            return;
        }
        let outcome = self.model.bindings().and_then(|(_, bindings)| {
            ShortcutRegistry::with_overrides(Platform::current(), &KeyboardSettings { bindings })
        });
        match outcome {
            Ok(registry) => self.shortcuts = registry,
            Err(error) => {
                self.report(None, copy::SETTINGS_SHORTCUT_REJECTED, error.to_string(), cx)
            }
        }
    }

    fn rebind(&mut self, id: &'static str, rebinding: Rebinding, cx: &mut Context<Self>) {
        let outcome = self.model.bindings().and_then(|(key, _)| {
            self.shortcuts.rebind(id, rebinding).map(|binding| (key, binding))
        });
        match outcome {
            Ok((key, binding)) => {
                self.clear_report(id, cx);
                self.apply_edit(SettingEdit { key, change: SettingChange::Binding(binding) }, cx)
            }
            Err(error) => self.report(
                Some(id.to_owned()),
                copy::SETTINGS_SHORTCUT_REJECTED,
                error.to_string(),
                cx,
            ),
        }
    }

    fn shortcut_action(&mut self, command: ShortcutCommand, cx: &mut Context<Self>) {
        match command {
            ShortcutCommand::Record(id) => self.recording = Some(id),
            ShortcutCommand::Rebind(id, rebinding) => self.rebind(id, rebinding, cx),
            ShortcutCommand::ResetAll => self.reset_all_shortcuts(cx),
        }
        cx.notify();
    }

    pub fn reset_all_shortcuts(&mut self, cx: &mut Context<Self>) {
        match self.model.bindings() {
            Ok((key, _)) => self.apply_edit(
                SettingEdit {
                    key,
                    change: SettingChange::Set(SettingValue::Bindings(BTreeMap::new())),
                },
                cx,
            ),
            Err(error) => self.report(
                Some(copy::SETTINGS_BINDINGS_SUBJECT.to_owned()),
                copy::SETTINGS_SHORTCUT_REJECTED,
                error.to_string(),
                cx,
            ),
        }
    }

    fn record(&mut self, id: &'static str, event: &KeyDownEvent, cx: &mut Context<Self>) {
        self.recording = None;
        if event.keystroke.key == KEY_ESCAPE {
            cx.notify();
            return;
        }
        match Chord::from_keystroke(&event.keystroke, Platform::current()) {
            Ok(chord) => self.rebind(id, Rebinding::Record(chord), cx),
            Err(error) => self.report(
                Some(id.to_owned()),
                copy::SETTINGS_SHORTCUT_REJECTED,
                error.to_string(),
                cx,
            ),
        }
        cx.notify();
    }

    fn close_open_dropdown(&mut self) -> bool {
        let models_open = self.models.menu.is_some();
        self.models.menu = None;
        self.accounts.close_menu() || models_open
    }

    fn clear_editing(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.revert_preview(cx);
    }

    fn preview_editing(&mut self, cx: &mut Context<Self>) {
        let pending = self.editing.clone();
        self.preview_draft(pending, cx);
    }

    fn settings_applied(&self, cx: &mut Context<Self>) {
        cx.emit(SettingsApplied);
        self.refresh_delivery(cx);
        let view = cx.entity();
        cx.defer(move |cx| {
            view.update(cx, |view, cx| {
                if let Some(draft) = view.previewing {
                    theme::preview(draft, cx);
                }
            });
        });
    }

    fn hover_preview(
        &mut self,
        key: &'static str,
        value: &'static str,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            self.preview_draft(Some((key, value.to_owned())), cx);
            self.hover_owner = Some(value);
        } else if self.hover_owner == Some(value) {
            self.revert_preview(cx);
            self.preview_editing(cx);
        }
    }

    fn preview_draft(&mut self, pending: Option<(&'static str, String)>, cx: &mut Context<Self>) {
        let Some((key, text)) = pending else {
            return self.revert_preview(cx);
        };
        let draft = self
            .model
            .row(key)
            .ok_or(SettingsEditRejection::StoredValueMissing)
            .and_then(|row| appearance_draft(row, &text));
        match draft {
            Ok(Some(draft)) => {
                theme::preview(draft, cx);
                self.previewing = Some(draft);
            }
            Ok(None) => self.revert_preview(cx),
            Err(reason) => {
                self.revert_preview(cx);
                if !copy::is_incomplete_number(reason) {
                    self.report(
                        Some(key.to_owned()),
                        copy::settings_rejection_summary(reason),
                        copy::labelled(Error::SettingsEdit { key, reason }, text),
                        cx,
                    );
                }
            }
        }
    }

    fn revert_preview(&mut self, cx: &mut Context<Self>) {
        self.hover_owner = None;
        if self.previewing.take().is_some() {
            theme::revert_preview(cx);
        }
    }

    fn begin(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let current = match self.model.display(key) {
            Some(SettingDisplay::Text(text)) => Ok(text.clone()),
            Some(SettingDisplay::Number { value, bounds }) => {
                Ok(copy::number_value(bounds.unit, *value))
            }
            Some(SettingDisplay::Derivations(_) | SettingDisplay::UnsetText) => Ok(String::new()),
            Some(_) => Err(SettingsEditRejection::ValueKindMismatch),
            None => Err(SettingsEditRejection::StoredValueMissing),
        };
        match current {
            Ok(text) => {
                self.editing = Some((key, text));
                cx.notify();
            }
            Err(reason) => self.reject(key, reason, cx),
        }
    }

    fn commit_syntax_hex(&mut self, kind: SyntaxKind, cx: &mut Context<Self>) {
        let key = SettingId::SyntaxColors.key();
        let Some((_, text)) = self.syntax_hex.take().filter(|(editing, _)| *editing == kind) else {
            return;
        };
        let Some(SettingDisplay::SyntaxColors(colors)) = self.model.display(key) else {
            self.reject(key, SettingsEditRejection::StoredValueMissing, cx);
            return;
        };
        match parse_syntax_color(&text) {
            Some(color) => {
                let mut next = colors.clone();
                next.insert(
                    theme::syntax_color_key(self.syntax_language, kind),
                    theme::syntax_color_hex(color),
                );
                self.apply_edit(
                    SettingEdit {
                        key,
                        change: SettingChange::Set(SettingValue::SyntaxColors(next)),
                    },
                    cx,
                );
            }
            None => self.reject(key, SettingsEditRejection::ValueKindMismatch, cx),
        }
        cx.notify();
    }

    fn type_edit(&mut self, key: &'static str, text: String, cx: &mut Context<Self>) {
        if self.editing.as_ref().is_some_and(|(pending, _)| *pending != key) {
            self.commit_editing(cx);
        }
        self.editing = Some((key, text));
        self.preview_editing(cx);
        cx.notify();
    }

    fn commit_editing(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.recording.take() {
            self.report(
                Some(id.to_owned()),
                copy::SETTINGS_SHORTCUT_REJECTED,
                copy::SETTINGS_SHORTCUT_RECORDING_CANCELLED.to_owned(),
                cx,
            );
        }
        let Some((key, text)) = self.editing.take() else {
            self.revert_preview(cx);
            return;
        };
        let Some(display) = self.model.display(key).cloned() else {
            self.reject(key, SettingsEditRejection::StoredValueMissing, cx);
            return;
        };
        match display {
            SettingDisplay::Number { value, bounds } => match copy::parse_number(bounds, &text) {
                Ok(parsed) if parsed == value => self.revert_preview(cx),
                Ok(parsed) => {
                    self.previewing = None;
                    self.apply_edit(
                        SettingEdit {
                            key,
                            change: SettingChange::Set(SettingValue::Number(parsed)),
                        },
                        cx,
                    )
                }
                Err(reason) => {
                    self.revert_preview(cx);
                    self.report(
                        Some(key.to_owned()),
                        copy::settings_rejection_summary(reason),
                        copy::labelled(Error::SettingsEdit { key, reason }, text),
                        cx,
                    )
                }
            },
            SettingDisplay::Choice { options, current } => {
                match options.iter().copied().find(|option| option.value() == text) {
                    Some(choice) if choice == current => self.revert_preview(cx),
                    Some(choice) => {
                        self.previewing = None;
                        self.apply_edit(
                            SettingEdit {
                                key,
                                change: SettingChange::Set(SettingValue::Choice(choice)),
                            },
                            cx,
                        )
                    }
                    None => {
                        self.revert_preview(cx);
                        self.reject(key, SettingsEditRejection::ValueKindMismatch, cx)
                    }
                }
            }
            SettingDisplay::Derivations(_) if text.trim().is_empty() => {}
            SettingDisplay::Derivations(_) => match parse_derivation(&text) {
                Ok(rule) => self.apply_edit(
                    SettingEdit { key, change: SettingChange::Derivations(ListEdit::Append(rule)) },
                    cx,
                ),
                Err(reason) => self.report(
                    Some(key.to_owned()),
                    copy::SETTINGS_RULE_REJECTED,
                    copy::labelled(Error::SettingsEdit { key, reason }, text),
                    cx,
                ),
            },
            SettingDisplay::Text(current) if current == text => {}
            SettingDisplay::UnsetText if text.is_empty() => {}
            _ => self.apply_edit(
                SettingEdit { key, change: SettingChange::Set(SettingValue::Text(text)) },
                cx,
            ),
        }
        cx.notify();
    }

    fn change_model(&mut self, change: impl FnOnce(&mut SettingsModel), cx: &mut Context<Self>) {
        let before = self.model.page().selected;
        change(&mut self.model);
        let category_changed = self.model.page().selected != before;
        if category_changed || self.agent_status_missing() {
            self.load_agent_status(cx);
        }
        if category_changed {
            self.load_snapshot_usage(cx);
            self.load_delivery(cx);
        }
    }

    fn select(&mut self, category: SettingCategory, cx: &mut Context<Self>) {
        self.commit_editing(cx);
        self.danger_confirming = false;
        self.change_model(|model| model.select(category), cx);
        self.clear_dialogs();
        self.managed = None;
        self.restart_model_refresh(cx);
        if let Some(updates) = &self.updates {
            updates.update(cx, |updates, cx| updates.read_cli_link(cx));
        }
        if category == SettingCategory::Agents {
            self.load_review_defaults(cx);
        }
        cx.notify();
    }

    fn set_scope(&mut self, scope: SettingScope, cx: &mut Context<Self>) {
        self.commit_editing(cx);
        self.danger_confirming = false;
        self.outcome.clear();
        self.clear_dialogs();
        self.change_model(|model| model.set_scope(scope), cx);
        match self.managed_page() {
            Some(page) if page.in_scope(scope) => {
                self.managed = Some((page, self.entry_state(page)));
                self.load_managed(page, cx);
            }
            _ => self.managed = None,
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.recording {
            self.record(id, event, cx);
            return;
        }
        if event.keystroke.key == KEY_ESCAPE && self.close_open_dropdown() {
            cx.notify();
            return;
        }
        if self.editing.is_none() {
            if event.keystroke.key == KEY_ESCAPE {
                if typing_in_field(window, cx) {
                    window.focus(&self.focus, cx);
                } else {
                    self.close(cx);
                }
            }
            return;
        }
        match event.keystroke.key.as_str() {
            KEY_ENTER | KEY_TAB => self.commit_editing(cx),
            KEY_ESCAPE => self.clear_editing(cx),
            _ => {}
        }
        cx.notify();
    }

    fn settings_file(&self, scope: SettingScope) -> Result<PathBuf> {
        match scope {
            SettingScope::Global => store::global_settings_path(&self.store),
            SettingScope::Repository => {
                let common = self.model.common().ok_or(Error::SettingsEdit {
                    key: copy::SETTINGS_FILE_SUBJECT.as_str(),
                    reason: SettingsEditRejection::NoRepository,
                })?;
                store::repository_settings_path(&self.store, repository_settings::identity(common)?)
            }
        }
    }

    fn open_as_file(&self, cx: &mut Context<Self>) {
        let outcome = self.settings_file(self.model.scope()).and_then(|path| {
            path.try_exists()
                .map_err(|error| Error::Validation { reason: error.to_string() })
                .map(|exists| (path, exists))
        });
        match outcome {
            Ok((path, true)) => cx.open_with_system(&path),
            Ok((path, false)) => self.report(
                Some(path.display().to_string()),
                copy::SETTINGS_OPEN_FAILED,
                copy::labelled(copy::SETTINGS_FILE_MISSING, path.display()),
                cx,
            ),
            Err(error) => self.report(None, copy::SETTINGS_OPEN_FAILED, error.to_string(), cx),
        }
    }

    fn scope_switch(&self, cx: &Context<Self>) -> AnyElement {
        layout::row(layout::NORMAL)
            .w_full()
            .children(
                [
                    (SettingScope::Global, copy::COMMON_APPLICATION),
                    (SettingScope::Repository, copy::COMMON_REPOSITORY),
                ]
                .map(|(scope, label)| {
                    control(
                        tab_pill(section_title(label), self.model.scope() == scope),
                        settings_scope_id(scope),
                        Role::Tab,
                        label,
                        press(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.set_scope(scope, cx)
                        })),
                    )
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .flex()
                    .justify_center()
                    .whitespace_nowrap()
                    .overflow_hidden()
                }),
            )
            .into_any_element()
    }

    fn handlers(cx: &mut Context<Self>) -> SettingRowHandlers {
        let view = cx.entity();
        let edit: ActionHandler<SettingEdit> = bind(&view, Self::request_edit);
        let begin: BeginEditHandler = bind(&view, Self::begin);
        let typer = view.clone();
        let typed: TypedEditHandler = Rc::new(move |key, text, cx| {
            typer.update(cx, |view, cx| view.type_edit(key, text, cx))
        });
        let hoverer = view.clone();
        let hover: HoverPreviewHandler = Rc::new(move |key, value, hovered, cx| {
            hoverer.update(cx, |view, cx| view.hover_preview(key, value, hovered, cx))
        });
        let committer = view.clone();
        let commit: ActionHandler<()> =
            Rc::new(move |_, cx| committer.update(cx, |view, cx| view.commit_editing(cx)));
        let languager = view.clone();
        let hex_typer = view.clone();
        let shortcut: ShortcutHandler = bind(&view, Self::shortcut_action);
        let syntax = SyntaxEditorHandlers {
            language: Rc::new(move |language, cx| {
                languager.update(cx, |view, cx| {
                    view.syntax_language = language;
                    view.syntax_hex = None;
                    cx.notify();
                })
            }),
            hex_typed: Rc::new(move |kind, text, cx| {
                hex_typer.update(cx, |view, cx| {
                    view.syntax_hex = Some((kind, text));
                    cx.notify();
                })
            }),
            hex_commit: bind(&view, Self::commit_syntax_hex),
        };
        SettingRowHandlers { edit, begin, typed, hover, commit, shortcut, syntax }
    }

    pub fn attach_updates(&mut self, updates: Entity<AppUpdates>, cx: &mut Context<Self>) {
        cx.observe(&updates, |_, _, cx| cx.notify()).detach();
        self.updates = Some(updates);
    }

    fn managed_rows(
        rows: &[ManagedRow],
        extra: &[ManagedRow],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let on_command = bind(&cx.entity(), Self::run_managed);
        rows.iter()
            .chain(extra)
            .map(|row| managed_row(row, &on_command).into_any_element())
            .collect()
    }

    fn retry_button(page: ManagedPage, cx: &mut Context<Self>) -> impl IntoElement {
        secondary_button(
            SETTINGS_MANAGED_RETRY_ID,
            copy::COMMON_RETRY,
            cx.listener(move |this, _: &ClickEvent, _, cx| this.select_managed(page, cx)),
        )
    }

    fn managed_body(&self, page: ManagedPage, state: &ManagedState, cx: &mut Context<Self>) -> Div {
        let entries = match state {
            _ if matches!(
                page,
                ManagedPage::TeamSpace | ManagedPage::AiHelp | ManagedPage::RepositoryAccess
            ) =>
            {
                Vec::new()
            }
            ManagedState::Loading => {
                vec![div().py_3().child(skeleton_rows(theme::PR_SKELETON_ROWS)).into_any_element()]
            }
            ManagedState::Failed => vec![Self::retry_button(page, cx).into_any_element()],
            ManagedState::Loaded(rows) if rows.is_empty() => {
                vec![muted_row(self.empty_line()).into_any_element()]
            }
            ManagedState::Loaded(_)
                if matches!(page, ManagedPage::GitAccounts | ManagedPage::ModelProviders) =>
            {
                Vec::new()
            }
            ManagedState::Loaded(rows) if page == ManagedPage::Companion => {
                vec![self.companion_page_body(rows, cx).into_any_element()]
            }
            ManagedState::Loaded(rows) => Self::managed_rows(rows, &self.outcome, cx),
        };
        let section = match page {
            ManagedPage::GitAccounts => Some(self.accounts_section(cx)),
            ManagedPage::TeamSpace => Some(match &self.spaces {
                Some(spaces) => SpacesView::page(spaces, cx),
                None => muted_row(copy::SPACE_UNAVAILABLE),
            }),
            ManagedPage::ModelProviders => Some(self.model_providers_section(cx)),
            ManagedPage::AiHelp => Some(self.ai_help_body(cx)),
            ManagedPage::RepositoryAccess => Some(self.repository_access_section(cx)),
            _ => None,
        };
        let body = match (page, copy::page_section_title(page, self.model.scope())) {
            (ManagedPage::UserLayers, _) => self.layers_section(entries, cx),
            (ManagedPage::ModelProviders, _) => match state {
                ManagedState::Loaded(rows) => self.model_provider_groups(rows, cx),
                _ => div().children(entries),
            },
            (_, Some(title)) => settings_group(title, None, entries),
            (_, None) => div().children(entries),
        };
        let updates = self
            .updates
            .as_ref()
            .filter(|_| page == ManagedPage::About)
            .map(|updates| updates.update(cx, |updates, cx| updates.settings_section(cx)));
        div().flex().flex_col().children(section).child(body).children(updates).children(
            (page == ManagedPage::GuestImage).then(|| {
                div().flex().pt_3().child(secondary_button(
                    GUEST_IMAGE_LICENCES_ID,
                    copy::GUEST_IMAGE_LICENCES,
                    cx.listener(|view, _: &ClickEvent, _, cx| {
                        let url = GUEST_IMAGE_LICENCES_URL.to_owned();
                        view.run_managed(ManagedCommand::OpenLink(url), cx)
                    }),
                ))
            }),
        )
    }

    fn empty_line(&self) -> ::texts::Text {
        match self.managed_page() {
            Some(ManagedPage::GitAccounts) => copy::ACCOUNTS_EMPTY,
            _ => copy::MANAGED_EMPTY,
        }
    }

    fn agent_status_group(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.model.page().selected != Some(SettingCategory::Agents) {
            return None;
        }
        let rows = match self.agent_status() {
            Some(status) => Some(agent_status_rows(status)),
            None => self.agent_status_loading.then(agent_status_loading_rows),
        };
        rows.map(|rows| {
            let reopen = secondary_button(
                SETTINGS_AGENT_SETUP_ID,
                copy::AGENT_SETUP_REOPEN,
                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(AgentSetupRequested)),
            );
            settings_group(
                copy::SETTINGS_GROUP_AGENT_STATUS,
                Some(reopen.into_any_element()),
                Self::managed_rows(&rows, &[], cx),
            )
        })
    }

    fn snapshot_usage_group(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.model.page().selected != Some(SettingCategory::Performance) {
            return None;
        }
        self.snapshot_usage.as_ref().map(|usage| {
            settings_group(
                copy::SETTINGS_GROUP_OFFLINE_STORAGE,
                None,
                Self::managed_rows(&snapshot_usage_rows(usage), &[], cx),
            )
        })
    }

    fn section_page(
        &self,
        page: &SettingsPage,
        body: impl IntoElement,
        actions: Option<AnyElement>,
        head_action: Option<AnyElement>,
    ) -> AnyElement {
        let header = match (self.managed_page(), page.selected) {
            (Some(managed), _) => Some((page_group(managed), copy::page_label(managed))),
            (None, Some(category)) => {
                Some((category_group(category), copy::category_label(category)))
            }
            (None, None) => None,
        };
        settings_page(
            header.map(|(group, title)| SettingsPageHeader {
                breadcrumb: copy::breadcrumb(
                    copy::COMMON_SETTINGS.as_str(),
                    copy::group_label(group),
                    &title,
                )
                .into(),
                title,
                about: self.managed_page().map(copy::page_about),
                action: head_action,
            }),
            body,
            actions,
        )
    }

    fn render_page(
        &self,
        page: &SettingsPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some((managed, state)) = self.managed.as_ref() {
            let actions = (*managed == ManagedPage::AiHelp).then(|| self.ai_help_actions(cx));
            let body = self.managed_body(*managed, state, cx);
            let head_action = self.model_page_head(cx);
            return self.section_page(page, body, actions.flatten(), head_action);
        }
        let scope = self.model.scope();
        let body = match (scope, self.model.target(), self.model.state()) {
            (_, _, SettingsState::Unavailable)
            | (SettingScope::Repository, RepositoryTarget::Unresolved, _) => {
                div().debug_selector(|| SETTINGS_UNAVAILABLE_SELECTOR.to_owned())
            }
            (SettingScope::Repository, RepositoryTarget::None, _) => {
                empty_state(copy::COMMON_NO_REPOSITORY_OPEN, None, SETTINGS_UNAVAILABLE_SELECTOR)
            }
            (SettingScope::Repository, RepositoryTarget::Remote, _) => {
                empty_state(copy::SETTINGS_REMOTE_STATE, None, SETTINGS_UNAVAILABLE_SELECTOR)
            }
            _ => {
                let handlers = Self::handlers(cx);
                let state = |key: &str| SettingRowState {
                    editing: self
                        .editing
                        .as_ref()
                        .filter(|(editing, _)| *editing == key)
                        .map(|(_, buffer)| buffer.as_str()),
                    recording: self.recording,
                    shortcuts: &self.shortcuts,
                    agent_status: self.agent_status(),
                    syntax: SyntaxEditorState {
                        language: self.syntax_language,
                        hex: self.syntax_hex.as_ref().map(|(kind, text)| (*kind, text.as_str())),
                    },
                };
                let searching = !page.hits.is_empty();
                let shown = if searching { &page.hits } else { &page.rows };
                let sections = setting_sections(shown, searching, |row| {
                    setting_block(
                        row,
                        scope,
                        state(row.descriptor.id.key()),
                        &handlers,
                        SettingRowHost { window: &mut *window, cx: &mut *cx },
                    )
                });
                let openpgp = self.model.signing.iter().any(|row| {
                    matches!(
                        &row.display,
                        SettingDisplay::Choice { current, .. }
                            if row.key == SigningKey::Format && *current == SettingChoice::OpenPgp
                    )
                });
                let (identity_rows, signing_rows): (Vec<_>, Vec<_>) = page
                    .signing
                    .iter()
                    .copied()
                    .filter(|row| openpgp || row.key != SigningKey::GpgProgram)
                    .partition(|row| row.key.is_identity());
                let addresses = self.model.noreply_addresses.iter().map(|address| {
                    let chosen = address.clone();
                    text_action(
                        SharedString::from(address.clone()),
                        copy::settings_use_address(address),
                        press(cx.listener(move |view, _, _, cx| {
                            let value = SettingValue::Text(chosen.clone());
                            view.apply_signing(SigningKey::UserEmail, SettingChange::Set(value), cx)
                        })),
                    )
                    .into_any_element()
                });
                let addresses = addresses.collect();
                let mut row_group = |title, rows: Vec<&SigningRow>, extra: Vec<AnyElement>| {
                    (!rows.is_empty()).then(|| {
                        settings_group(
                            title,
                            None,
                            rows.into_iter()
                                .map(|row| {
                                    signing_row(
                                        row,
                                        state(row.key.config_key()),
                                        &handlers,
                                        SettingRowHost { window: &mut *window, cx: &mut *cx },
                                    )
                                    .into_any_element()
                                })
                                .chain(extra),
                        )
                        .into_any_element()
                    })
                };
                let identity =
                    row_group(copy::SETTINGS_GROUP_COMMIT_AUTHOR, identity_rows, addresses);
                let signing = row_group(copy::SETTINGS_GROUP_SIGNING, signing_rows, Vec::new());
                let effective = (!page.signing.is_empty()).then(|| {
                    signing_effective_group(&page.signing, self.repository.is_some())
                        .into_any_element()
                });
                let preview = (self.model.page().selected == Some(SettingCategory::Appearance))
                    .then(|| appearance_preview().into_any_element());
                settings_groups(
                    sections
                        .into_iter()
                        .chain(identity)
                        .chain(signing)
                        .chain(effective)
                        .chain(self.agent_status_group(cx).map(IntoElement::into_any_element))
                        .chain(self.review_defaults_group(cx).map(IntoElement::into_any_element))
                        .chain(self.snapshot_usage_group(cx).map(IntoElement::into_any_element))
                        .chain(self.delivery_group(cx).map(IntoElement::into_any_element))
                        .chain(preview)
                        .chain(self.danger_zone(cx)),
                )
            }
        };
        self.section_page(page, body, None, None)
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.ai_help_activation.is_none() {
            self.ai_help_activation =
                Some(cx.observe_window_activation(window, |this, window, cx| {
                    if window.is_window_active() && this.managed_page() == Some(ManagedPage::AiHelp)
                    {
                        this.refresh_ai_help(cx);
                    }
                }));
        }
        if self.focus_out.is_none() {
            self.focus_out = Some(
                cx.on_focus_out(&self.focus, window, |this, _, _, cx| this.commit_editing(cx)),
            );
        }
        let search_input = self.search.get_or_insert_with(|| {
            SearchInput::new(copy::COMMON_SEARCH, window, cx, |view, query, _, cx| {
                view.change_model(|model| model.set_query(query), cx);
                cx.notify();
            })
        });
        search_input.relabel(window, cx);
        search_input.sync(self.model.query(), window, cx);
        let search_state = search_input.state().clone();
        let page = self.model.page();
        let entity = cx.entity();
        let on_select: ActionHandler<SettingCategory> = bind(&entity, Self::select);
        let search = input_field(&search_state).on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, _, cx| this.commit_editing(cx)),
        );
        let on_managed: ActionHandler<ManagedPage> = bind(&cx.entity(), Self::select_managed);
        let scope = (self.repository.is_some() || self.model.scope() == SettingScope::Repository)
            .then(|| self.scope_switch(cx));
        let tree = settings_tree(
            SettingsTreeHead { scope, search: search.into_any_element() },
            &page.categories,
            page.selected,
            &on_select,
            &page.pages,
            self.managed_page(),
            &on_managed,
        );
        let page = self.render_page(&page, window, cx);
        let account_modal = self.account_modal(window, cx);
        let gitvane_modal = self.gitvane_modal(window, cx);
        let question_modal = self.question_modal(window, cx);
        let model_modal = self.model_modal(window, cx);
        let layer_modal = self.layer_modal(window, cx);
        let companion_dialog = self.companion_dialog(window, cx);
        let close = div().debug_selector(|| SETTINGS_CLOSE_ID.to_owned()).child(back_action(
            SETTINGS_CLOSE_ID,
            copy::COMMON_CLOSE,
            press(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
        ));
        let controls = self.managed.is_none().then(|| {
            [text_action(
                SETTINGS_OPEN_FILE_ID,
                copy::SETTINGS_OPEN_AS_FILE,
                press(cx.listener(|this, _: &ClickEvent, _, cx| this.open_as_file(cx))),
            )
            .into_any_element()]
        });
        let subtitle = (self.model.scope() == SettingScope::Repository)
            .then_some(self.repository.as_deref())
            .flatten()
            .and_then(Path::file_name)
            .map(|name| SharedString::from(name.to_string_lossy().into_owned()));
        settings_shell(copy::COMMON_SETTINGS.as_str(), subtitle, controls, close, tree, page)
            .debug_selector(|| SETTINGS_VIEW_SELECTOR.to_owned())
            .children(account_modal)
            .children(gitvane_modal)
            .children(companion_dialog)
            .children(question_modal)
            .children(model_modal)
            .children(layer_modal)
            .track_focus(&self.focus)
            .when(self.recording.is_some() || self.editing.is_some(), |view| {
                view.key_context(TAB_OWNER_CONTEXT)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.commit_editing(cx);
                    (!this.focus.contains_focused(window, cx))
                        .then(|| window.focus(&this.focus, cx));
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.key_down(event, window, cx)
            }))
    }
}
