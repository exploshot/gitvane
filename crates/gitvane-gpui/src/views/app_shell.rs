mod account_watch;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use git_engine::RepositoryWatchImpact;
use gitvane_core::remote_repository_events::RepositoryEvents;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, Context, Entity, EntityId, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, Point, Render, ScrollHandle, SharedString,
    StyleRefinement, Subscription, WeakEntity, Window, deferred, div, px, rgb,
};
use providers::avatar::AvatarFetcher;

use gpui_component::input::{MoveDown, MoveUp};

use crate::atoms::{ActionHandler, FocusRing, SearchInput};
use crate::avatar_images;
use crate::copy;
use crate::element_ids::{
    KEY_ENTER, KEY_ESCAPE, SHELL_STAGE_SELECTOR, TAB_RESTORING_BODY_ID, TAB_UNAVAILABLE_BODY_ID,
};
use crate::jobs::{JobTracking, spawn_tracked_with, track};
use crate::managed::ManagedBackend;
use crate::messages::{
    MessageCentre, MessageKey, MessageKind, MessageSeverity, ToastAction, deliver_from_task,
};
use crate::model::{
    ChromeAction, CloneTarget, CommandKind, CommandPalette, CommitDrafts, FirstRun,
    HostLookupReports, LocalPullRequestGroup, ManagedPage, MergeShortcutKind, PaletteAction,
    PaletteEntry, PaletteSources, PaletteStep, PaletteTarget, RemoteHealth, RemoteHealthBoard,
    RemoteStep, RepositoryAction, RepositoryChoice, RepositoryDisplay, RepositoryShortcut,
    RepositoryTarget, ReviewKey, ReviewMode, ReviewPanes, ReviewTarget, ReviewVerdict, RunDraft,
    SavedAction, SavedKind, SettingsDestination, ShellHistory, ShellNavigation, ShellPage,
    SourceDialogAction, SourceField, SourceForm, SourceKind, TabDrag, TabEntry, TabKey, TabModel,
    TabRect, TabStatus, TaskBase, WizardStep, default_clone_folder, local_listing_error,
    palette_entries, repository_display, unavailable_line, unavailable_reason,
};
use crate::molecules::{
    FocusTrap, IssueClick, WindowControlHandler, dismissable_overlay, perform_window_control,
    window_resize_edges,
};
use crate::organisms::{
    PickHandler, RecoveryHandlers, RecoveryNotice, RepositoryTab, ReviewAction, TabPressHandler,
    TabScroll, TabStrip, command_palette, icon_rail, palette_child_index, repository_recovery,
    shortcuts_modal, source_dialog, tab_strip,
};
use crate::picker::{directory_options, picked_paths};
use crate::quit;
use crate::remote::RemoteRuntime;
use crate::runtime::{RepositoryRuntime, is_remote_path};
use crate::shortcuts::{
    APP_SHELL_CONTEXT, CloseTab, CommitStaged, DiffNextHunk, DiffPreviousHunk, FetchRepository,
    FocusNext, FocusPrev, FocusSearch, MoveCommitDown, MoveCommitUp, MoveTabLeft, MoveTabRight,
    NewTab, OPEN_COMMAND_PALETTE_ID, OpenCommandPalette, OpenSettings, OpenShortcuts, Platform,
    PullRepository, PushRepository, RefreshRepositories, ReviewApprove, ReviewAutoMerge,
    ReviewComment, ReviewFit, ReviewMarkRead, ReviewMerge, ReviewNextCheckError, ReviewNextFile,
    ReviewNextPullRequest, ReviewNextStack, ReviewNextThread, ReviewPreviousCheckError,
    ReviewPreviousFile, ReviewPreviousPullRequest, ReviewPreviousStack, ReviewPreviousThread,
    ReviewRequestChanges, ReviewShortcutHelp, ReviewShowConstellation, ReviewShowFiles,
    ReviewSubmit, ReviewToggleCheckWrap, ReviewToggleNode, ReviewToggleTree, ShortcutRegistry,
    ShowAgents, ShowPullRequests, ShowRepository, StageSelected, TEXT_FIELD_CONTEXT,
    TEXT_FIELD_TAB_OWNER_CONTEXT, ToggleBlame, UnstageSelected, ZoomIn, ZoomOut, ZoomReset,
    rebind_keys,
};
use crate::theme;
use crate::views::{
    AccountsRestored, AccountsSettingsRequested, AgentSetupRequested, AgentSetupSettingsRequested,
    AgentWorktreeRequested, AgentsView, DashboardEvent, DashboardView, FeedbackView,
    ForgeCloneEvent, ForgeCloneView, ForgeWizardRequested, IssueRequested,
    LocalPullRequestRequested, MultiplanReviewRequested, OfflineStateChanged, PlanStackRequested,
    ProviderAccountsChanged, PullRequestPanel, RepositoryActionRequested, RepositoryEvent,
    RepositoryHeader, RepositoryView, ReviewEvent, ReviewRequested, ReviewView, SettingsApplied,
    SettingsClosed, SettingsView, SpaceSettingsRequested, SpacesView, StatusFooter,
};
use shared_errors::Error;
use shared_types::endpoint::is_remote_endpoint;
use shared_types::provider::ProviderKind;
use shared_types::remote_clone::RemoteCloneRequest;
use shared_types::remote_connect::{
    RemoteDirectoryListing, RemoteDirectoryRequest, RemoteRepositoryEvent,
    RemoteRepositoryEventKind, SshConfigHost,
};
use shared_types::remote_events::InvalidationKind;
use shared_types::settings_schema::SettingCategory;
use shared_types::{AfterReviewSubmit, AgentRunId, AppSettings, DiffScope};
use shared_types::{
    CommitMoveDirection, RepositoryUnavailableReason, WorkspaceSession, WorkspaceTab,
};
use store::{SqlStore, get_workspace_session, put_workspace_session};
use tokio::sync::broadcast;
use workspace_runtime::operational_settings::{InterfaceZoom, app_settings, zoom_interface};
use workspace_runtime::pull_request_sync_coordinator::{ProviderState, SaasState, SyncEvent};
use workspace_runtime::recent_repositories::{RemoteRecentTarget, remote_recent_target};

const WORKSPACE_TAB_SURFACE: &str = "graph";
const LOCAL_REVIEW_SURFACE_PREFIX: &str = "localReview:";
const TAB_ID_PREFIX: &str = "tab-";

enum ReviewOrigin {
    Tab(TabKey),
    Page(ShellPage),
}

enum TabContent {
    Open(Entity<RepositoryView>),
    Deferred,
    Restoring,
    Unavailable(Option<RepositoryUnavailableReason>, Option<SharedString>),
}

enum TabBody {
    Repository { path: PathBuf, content: TabContent },
    Review { key: ReviewKey, view: Entity<ReviewView> },
}

struct OpenRepository {
    body: TabBody,
    reconnect: Option<String>,
    label: SharedString,
    id: String,
    surface: String,
}

fn path_text(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(|| Error::Validation { reason: copy::TAB_PATH_NOT_UTF8.to_owned() })
}

fn tab_status(
    open: &OpenRepository,
    remote: Option<&RemoteRuntime>,
    health: &RemoteHealthBoard,
    mut observe: impl FnMut(&str, &Result<String, Error>),
) -> TabStatus {
    let TabBody::Repository { path, content } = &open.body else {
        return TabStatus::Review;
    };
    let status = match content {
        TabContent::Restoring => TabStatus::Restoring,
        TabContent::Unavailable(..) => TabStatus::Unavailable,
        TabContent::Open(_) | TabContent::Deferred => TabStatus::for_path(path, |endpoint| {
            let host = match remote {
                Some(remote) => remote.host_name(endpoint),
                None => Err(Error::RemoteSessionUnavailable),
            };
            observe(endpoint, &host);
            host
        }),
    };
    status.observed(health.health(path))
}

fn shown_repository(
    tab: &WorkspaceTab,
    remote: Option<&RemoteRuntime>,
) -> Result<Option<(PathBuf, SharedString)>, Error> {
    let local_review = tab.surface.starts_with(LOCAL_REVIEW_SURFACE_PREFIX);
    let Some(path) =
        tab.repository_path.as_deref().filter(|_| tab.review.is_none() && !local_review)
    else {
        return Ok(None);
    };
    let path = PathBuf::from(path);
    let label = match repository_display(&path, remote) {
        Ok(display) => SharedString::from(display.name),
        Err(Error::RemoteSessionUnavailable) => SharedString::from(tab.title.clone()),
        Err(error) => return Err(error),
    };
    Ok(Some((path, label)))
}

impl OpenRepository {
    fn reopen_uri(&self) -> Option<String> {
        self.reconnect.clone().or_else(|| self.path().map(|path| path.display().to_string()))
    }

    fn path(&self) -> Option<&Path> {
        match &self.body {
            TabBody::Repository { path, .. } => Some(path),
            TabBody::Review { .. } => None,
        }
    }

    fn view(&self) -> Option<&Entity<RepositoryView>> {
        match &self.body {
            TabBody::Repository { content: TabContent::Open(view), .. } => Some(view),
            _ => None,
        }
    }

    fn review(&self) -> Option<&Entity<ReviewView>> {
        match &self.body {
            TabBody::Review { view, .. } => Some(view),
            TabBody::Repository { .. } => None,
        }
    }
}

impl TabEntry for OpenRepository {
    fn key(&self) -> TabKey {
        match &self.body {
            TabBody::Repository { path, .. } => TabKey::Repository(path.clone()),
            TabBody::Review { key, .. } => TabKey::Review(key.clone()),
        }
    }
}

pub struct AppShell {
    dashboard: Entity<DashboardView>,
    messages: Entity<MessageCentre>,
    footer: Entity<StatusFooter>,
    root_focus: FocusHandle,
    repository_runtime: Option<RepositoryRuntime>,
    tabs: TabModel<OpenRepository>,
    tab_scroll: Rc<TabScroll>,
    tab_drag: Option<TabDrag<usize>>,
    tab_pointer: (f32, f32),
    host_lookup_reports: HostLookupReports,
    remote_health: RemoteHealthBoard,
    foreign: Vec<(usize, WorkspaceTab)>,
    foreign_active: Option<String>,
    last_repository: Option<PathBuf>,
    review_origins: HashMap<TabKey, ReviewOrigin>,
    review_panes: Entity<ReviewPanes>,
    session_save_failed: bool,
    automatic_fetch_settings_failed: bool,
    saved_on_dashboard: bool,
    local_pull_requests_generation: u64,
    window_observers: Option<(Subscription, Subscription, Subscription)>,
    drafts: Rc<RefCell<CommitDrafts>>,
    navigation: ShellNavigation,
    history: ShellHistory,
    tab_menu_open: bool,
    source_menu_open: bool,
    account_menu_open: bool,
    source_dialog: Option<SourceForm>,
    forge_clone: Option<Entity<ForgeCloneView>>,
    first_run: FirstRun,
    last_clone_folder: Option<String>,
    return_to_clone: bool,
    sessions_error_reported: bool,
    feedback: Entity<FeedbackView>,
    clone_target_focus: FocusRing,
    source_focus: FocusHandle,
    focus_source: bool,
    settings: Option<Entity<SettingsView>>,
    spaces: Option<Entity<SpacesView>>,
    focus_settings: bool,
    agents: Option<Entity<AgentsView>>,
    focus_agents: bool,
    tab_agents: Option<(PathBuf, usize)>,
    store: Option<Arc<SqlStore>>,
    backend: Option<ManagedBackend>,
    account_watch: Option<gpui::Task<()>>,
    palette: CommandPalette,
    palette_scroll: ScrollHandle,
    palette_input: Option<SearchInput>,
    palette_return_focus: Option<FocusHandle>,
}

impl AppShell {
    pub fn new(
        dashboard: Entity<DashboardView>,
        messages: Entity<MessageCentre>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_registry(
            dashboard,
            messages,
            ShortcutRegistry::defaults(Platform::current()),
            cx,
        )
    }

    pub fn with_registry(
        dashboard: Entity<DashboardView>,
        messages: Entity<MessageCentre>,
        registry: ShortcutRegistry,
        cx: &mut Context<Self>,
    ) -> Self {
        let footer_dashboard = dashboard.clone();
        cx.set_global(registry);
        let footer = cx.new(|cx| StatusFooter::new(messages.clone(), footer_dashboard, cx));
        cx.observe(&footer, |_, _, cx| cx.notify()).detach();
        let (feedback_messages, feedback_jobs, feedback_handle) = {
            let dashboard = dashboard.read(cx);
            (messages.clone(), dashboard.jobs().clone(), dashboard.runtime_handle())
        };
        match AvatarFetcher::new() {
            Ok(fetcher) => {
                avatar_images::install(
                    Arc::new(fetcher),
                    feedback_handle.clone(),
                    messages.clone(),
                    cx,
                );
            }
            Err(error) => messages.update(cx, |messages, cx| {
                messages.push(copy::AVATAR_CLIENT_UNAVAILABLE, Some(error.to_string()), cx)
            }),
        }
        let feedback =
            cx.new(|cx| FeedbackView::new(feedback_messages, feedback_jobs, feedback_handle, cx));
        Self {
            dashboard,
            messages,
            footer,
            root_focus: cx.focus_handle(),
            repository_runtime: None,
            tabs: TabModel::default(),
            tab_scroll: Rc::default(),
            tab_drag: None,
            tab_pointer: (0.0, 0.0),
            host_lookup_reports: HostLookupReports::default(),
            remote_health: RemoteHealthBoard::default(),
            foreign: Vec::new(),
            foreign_active: None,
            last_repository: None,
            review_origins: HashMap::new(),
            review_panes: cx.new(|_| ReviewPanes::default()),
            session_save_failed: false,
            automatic_fetch_settings_failed: false,
            saved_on_dashboard: false,
            local_pull_requests_generation: 0,
            window_observers: None,
            drafts: Rc::default(),
            navigation: ShellNavigation::new(),
            history: ShellHistory::new(ShellPage::Dashboard),
            tab_menu_open: false,
            source_menu_open: false,
            account_menu_open: false,
            source_dialog: None,
            forge_clone: None,
            first_run: FirstRun::AwaitingAccounts,
            last_clone_folder: None,
            return_to_clone: false,
            sessions_error_reported: false,
            feedback,
            clone_target_focus: FocusRing::default(),
            source_focus: cx.focus_handle(),
            focus_source: false,
            settings: None,
            spaces: None,
            focus_settings: false,
            agents: None,
            focus_agents: false,
            tab_agents: None,
            store: None,
            backend: None,
            account_watch: None,
            palette: CommandPalette::default(),
            palette_scroll: ScrollHandle::new(),
            palette_input: None,
            palette_return_focus: None,
        }
    }

    pub fn with_repository(mut self, runtime: RepositoryRuntime, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&self.dashboard, |this, _, event: &DashboardEvent, cx| match event {
            DashboardEvent::Opened(path) => {
                this.open_repository(path.clone(), cx);
                if path.to_str().is_some_and(is_remote_endpoint)
                    && std::mem::take(&mut this.return_to_clone)
                {
                    this.return_to_clone_dialog(path, cx);
                }
            }
            DashboardEvent::OpenedRemote { endpoint, reconnect } => {
                this.open_remote_repository(endpoint.clone(), reconnect.clone(), cx);
                if std::mem::take(&mut this.return_to_clone) {
                    this.return_to_clone_dialog(endpoint, cx);
                }
            }
            DashboardEvent::OpenClone => this.open_source_dialog(SourceKind::Clone, cx),
            DashboardEvent::ShowPullRequests => this.select_page(ShellPage::PullRequests, cx),
            DashboardEvent::ShowProgramme(id) => {
                this.update_pull_requests(cx, |panel, cx| panel.open_programme(id, cx))
            }
            DashboardEvent::ShowReview(target) => this.open_review((**target).clone(), cx),
            DashboardEvent::ShowAgents(run) => this.show_agent_run(*run, cx),
            DashboardEvent::ReopenFailed { path, detail } => {
                let failure = detail.clone().map(SharedString::from);
                this.return_to_clone &= detail.is_none();
                for open in this.tabs.iter_mut() {
                    if open.reopen_uri().as_deref() == Some(path.as_str())
                        && let TabBody::Repository {
                            content: TabContent::Unavailable(_, slot), ..
                        } = &mut open.body
                    {
                        slot.clone_from(&failure);
                    }
                }
                cx.notify();
            }
        })
        .detach();
        if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
            cx.subscribe(&panel, |this, _, _: &AccountsRestored, cx| {
                this.relink_open_repositories(cx)
            })
            .detach();
            cx.subscribe(&panel, |this, _, _: &OfflineStateChanged, cx| {
                for view in this.open_repository_views() {
                    view.update(cx, |view, cx| view.refresh_offline_marks(cx));
                }
            })
            .detach();
            cx.subscribe(&panel, |this, _, _: &AccountsSettingsRequested, cx| {
                this.open_settings(SettingsDestination::Managed(ManagedPage::GitAccounts), cx)
            })
            .detach();
            cx.subscribe(&panel, |this, _, _: &PlanStackRequested, cx| this.plan_stack(cx))
                .detach();
            cx.subscribe(&panel, |this, _, event: &RepositoryActionRequested, cx| {
                match &event.0 {
                    RepositoryAction::Open(Some(path)) => {
                        this.open_repository(PathBuf::from(path), cx)
                    }
                    RepositoryAction::Open(None) => this.open_repository_picker(cx),
                    RepositoryAction::Clone => this.open_source_dialog(SourceKind::Clone, cx),
                }
                cx.notify();
            })
            .detach();
            cx.subscribe(&panel, |this, _, event: &LocalPullRequestRequested, cx| {
                this.open_local_pull_request(&event.path, event.id.clone(), cx)
            })
            .detach();
            cx.subscribe(&panel, |this, _, event: &IssueRequested, cx| this.open_issue(event, cx))
                .detach();
            cx.subscribe(&panel, |this, _, event: &ReviewRequested, cx| {
                this.open_review(event.0.clone(), cx)
            })
            .detach();
            cx.subscribe(&panel, |this, _, event: &MultiplanReviewRequested, cx| {
                if this.navigation.page() == ShellPage::PullRequests {
                    this.open_review(event.0.clone(), cx)
                }
            })
            .detach();
        }
        cx.observe(&self.dashboard, |this, dashboard, cx| {
            let recents = dashboard.read(cx).every_recent();
            for view in this.tabs.tabs().iter().filter_map(OpenRepository::view) {
                view.update(cx, |view, cx| view.set_recents(recents.clone(), cx));
            }
            this.settle_first_run(cx);
        })
        .detach();
        if let Some(remote) = runtime.remote() {
            self.watch_remote_health(remote.subscribe_repository_events(), cx);
        }
        if let Some(events) = runtime.subscribe_sync_events() {
            self.watch_sync_faults(events, runtime.clone(), cx);
        }
        self.first_run_wizard(&runtime, cx);
        self.repository_runtime = Some(runtime);
        self
    }

    fn watch_sync_faults(
        &self,
        mut events: broadcast::Receiver<SyncEvent>,
        runtime: RepositoryRuntime,
        cx: &mut Context<Self>,
    ) {
        let messages = self.messages.clone();
        cx.spawn(async move |_this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let mut batch = SyncBatch::default();
                match events.recv().await {
                    Ok(event) => batch.push(event),
                    Err(broadcast::error::RecvError::Lagged(missed)) => batch.missed += missed,
                    Err(broadcast::error::RecvError::Closed) => return,
                }
                let closed = loop {
                    match events.try_recv() {
                        Ok(event) => batch.push(event),
                        Err(broadcast::error::TryRecvError::Lagged(missed)) => {
                            batch.missed += missed
                        }
                        Err(broadcast::error::TryRecvError::Empty) => break false,
                        Err(broadcast::error::TryRecvError::Closed) => break true,
                    }
                };
                if batch.missed > 0 {
                    match runtime.sync_state_events() {
                        Ok(current) => {
                            batch.states.clear();
                            for event in current {
                                batch.push(event);
                            }
                        }
                        Err(error) => {
                            messages.update(cx, |messages, cx| {
                                messages.push_error(copy::REVIEW_SYNC_FAULT, &error, cx)
                            });
                        }
                    }
                }
                announce_sync_batch(&messages, batch, cx);
                if closed {
                    return;
                }
            }
        })
        .detach();
    }

    fn watch_remote_health(&self, repository_events: RepositoryEvents, cx: &mut Context<Self>) {
        let RepositoryEvents { subscription, mut events } = repository_events;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let _subscription = subscription;
            while let Some(event) = events.recv().await {
                let Some(shell) = this.upgrade() else { return };
                shell.update(cx, |shell, cx| {
                    let before = shell.remote_health.health(Path::new(event.endpoint()));
                    for recovered in shell.remote_health.apply(&event) {
                        shell.retire_watch_stopped(recovered, cx);
                    }
                    if let Err(error) = shell.remap_reconnected_tabs(&event, cx) {
                        shell.report(copy::REOPEN_FAILED, error, cx);
                    }
                    let after = shell.remote_health.health(Path::new(event.endpoint()));
                    let newly_stopped = after == Some(RemoteHealth::NotWatching) && before != after;
                    shell.apply_remote_invalidation(&event, newly_stopped, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn remap_reconnected_tabs(
        &mut self,
        event: &RemoteRepositoryEvent,
        cx: &mut Context<Self>,
    ) -> Result<(), Error> {
        if !matches!(event.event(), RemoteRepositoryEventKind::Reconnected { .. }) {
            return Ok(());
        }
        let replacements = self
            .tabs
            .tabs()
            .iter()
            .enumerate()
            .filter_map(|(index, open)| open.path().map(|path| (index, open, path)))
            .map(|(index, open, path)| {
                crate::model::reconnected_repository(path, &open.label, event)
                    .map(|path| path.map(|path| (index, path)))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let replacements: Vec<_> = replacements.into_iter().flatten().collect();
        if replacements.is_empty() {
            return Ok(());
        }
        for (index, path) in replacements {
            self.retire_tab_messages(index, cx);
            let open = self.tabs.get_mut(index).ok_or_else(|| {
                gitvane_core::live_jobs::connection_failure(
                    shared_errors::RemoteConnectError::InvalidEvent,
                )
            })?;
            open.body = TabBody::Repository { path, content: TabContent::Deferred };
        }
        self.tab_changed(cx);
        Ok(())
    }

    fn apply_remote_invalidation(
        &mut self,
        event: &RemoteRepositoryEvent,
        newly_stopped: bool,
        cx: &mut Context<Self>,
    ) {
        let RemoteRepositoryEventKind::Invalidated { kind, .. } = event.event() else { return };
        match kind {
            InvalidationKind::Changed | InvalidationKind::ResyncRequired => {
                let views = self
                    .tabs
                    .tabs()
                    .iter()
                    .filter(|open| open.path().and_then(Path::to_str) == Some(event.endpoint()))
                    .filter_map(OpenRepository::view);
                for view in views {
                    view.update(cx, |view, cx| {
                        view.refresh_impact(&RepositoryWatchImpact::everything(), cx)
                    });
                }
            }
            InvalidationKind::WatchStopped if newly_stopped => {
                self.report_watch_stopped(event.endpoint().to_owned(), cx)
            }
            InvalidationKind::WatchStopped => {}
        }
    }

    fn retire_watch_stopped(&self, endpoint: String, cx: &mut Context<Self>) {
        let key = MessageKey::bare(endpoint, MessageKind::RemoteWatchStopped);
        self.messages.update(cx, |messages, cx| messages.dismiss_key(&key, cx));
    }

    fn report_watch_stopped(&mut self, endpoint: String, cx: &mut Context<Self>) {
        let remote = self.remote_runtime();
        let name = match repository_display(Path::new(&endpoint), remote.as_deref()) {
            Ok(display) => display.name,
            Err(error) => return self.report(copy::REMOTE_WATCH_STOPPED, error, cx),
        };
        let shell = cx.weak_entity();
        let messages = self.messages.clone();
        let key = MessageKey::bare(endpoint.clone(), MessageKind::RemoteWatchStopped);
        let action = ToastAction::new(copy::REWATCH_REMOTE, move |_, cx| {
            let endpoint = endpoint.clone();
            if shell.update(cx, |shell, cx| shell.restart_watch(endpoint, cx)).is_err() {
                messages
                    .update(cx, |messages, cx| messages.push(copy::REMOTE_WATCH_STOPPED, None, cx));
            }
        });
        let jobs = self.dashboard.read(cx).jobs().clone();
        let action = action.tracked(jobs, copy::JOB_REWATCHING_REMOTE);
        self.messages.update(cx, |messages, cx| {
            messages.push_keyed_with_action(key, copy::REMOTE_WATCH_STOPPED, name, action, cx)
        });
    }

    fn restart_watch(&mut self, endpoint: String, cx: &mut Context<Self>) {
        if !matches!(
            self.remote_health.health(Path::new(&endpoint)),
            Some(RemoteHealth::NotWatching)
        ) {
            return;
        }
        let Some(remote) = self.remote_runtime() else {
            let reason = copy::REMOTE_RUNTIME_UNAVAILABLE.to_owned();
            return self.report(copy::REMOTE_WATCH_STOPPED, Error::Validation { reason }, cx);
        };
        let restarting = remote.restart_watch(&endpoint);
        let messages = self.messages.clone();
        let jobs = self.dashboard.read(cx).jobs().clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_REWATCHING_REMOTE, restarting, cx).await;
            if outcome.is_ok()
                && let Some(shell) = this.upgrade()
            {
                shell.update(cx, |shell, cx| {
                    shell.remote_health.rewatched(&endpoint);
                    shell.retire_watch_stopped(endpoint, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn with_settings(
        mut self,
        store: Arc<SqlStore>,
        backend: ManagedBackend,
        cx: &mut Context<Self>,
    ) -> Self {
        let messages = self.messages.clone();
        let jobs = self.dashboard.read(cx).jobs().clone();
        let applied_store = Arc::clone(&store);
        self.feedback.update(cx, |feedback, cx| feedback.attach_store(Arc::clone(&store), cx));
        let store_handle = Arc::clone(&store);
        self.watch_account_hints(&backend, cx);
        let shared_backend = backend.clone();
        let flow_backend = backend.flow_backend();
        let agent_run_backend = backend.agent_run_backend();
        let agents_messages = messages.clone();
        let agents_jobs = jobs.clone();
        let agents = cx.new(|cx| {
            AgentsView::new(flow_backend, agent_run_backend, agents_messages, agents_jobs, cx)
        });
        cx.observe(&agents, |this, agents, cx| {
            let active = agents.read(cx).active_run_ids();
            if let Some(settings) = this.settings.clone() {
                settings.update(cx, |settings, cx| settings.agent_runs_changed(active, cx));
            }
            let running = agents.read(cx).running_agents();
            if this.tab_agents != running {
                this.tab_agents = running;
                cx.notify();
            }
            let runs = agents.read(cx).run_rows();
            this.dashboard.update(cx, |dashboard, cx| dashboard.set_agent_runs(runs, cx));
        })
        .detach();
        self.spaces =
            backend.space_backend().map_err(|error| tracing::warn!(%error)).ok().map(|spaces| {
                cx.new(|cx| SpacesView::new(spaces, jobs.clone(), messages.clone(), cx))
            });
        if let Some(spaces) = &self.spaces {
            cx.subscribe(spaces, |this, _, event: &SpaceSettingsRequested, cx| {
                this.open_settings(SettingsDestination::Managed(event.0), cx)
            })
            .detach();
        }
        let spaces = self.spaces.clone();
        let settings = cx.new(|cx| {
            let mut view = SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx);
            view.attach_managed(backend, cx);
            if let Some(spaces) = spaces {
                view.attach_spaces(spaces, cx);
            }
            view
        });
        cx.subscribe(&settings, move |this, _, _: &SettingsApplied, cx| {
            this.apply_settings(&applied_store, cx)
        })
        .detach();
        cx.subscribe(&settings, |this, _, _: &ProviderAccountsChanged, cx| {
            this.provider_accounts_changed(cx)
        })
        .detach();
        cx.subscribe(&settings, |this, _, _: &AgentSetupRequested, cx| {
            if let Some(agents) = this.agents.clone() {
                agents.update(cx, |agents, cx| agents.open_setup(cx));
            }
            this.select_page(ShellPage::Agents, cx);
        })
        .detach();
        cx.subscribe(&settings, |this, _, _: &ForgeWizardRequested, cx| {
            this.open_forge_clone(Some(WizardStep::Welcome), cx)
        })
        .detach();
        cx.subscribe(&settings, |this, _, _: &SettingsClosed, cx| {
            this.navigation.close_overlay();
            this.show_page(cx)
        })
        .detach();
        cx.subscribe(&agents, |this, _, event: &AgentSetupSettingsRequested, cx| {
            this.open_settings(SettingsDestination::Managed(event.0), cx)
        })
        .detach();
        cx.subscribe(&agents, |this, _, event: &AgentWorktreeRequested, cx| {
            this.open_repository(event.0.clone(), cx)
        })
        .detach();
        self.settings = Some(settings);
        self.agents = Some(agents);
        self.store = Some(store_handle);
        self.backend = Some(shared_backend);
        if let Some(settings) = self.stored_settings(cx) {
            self.apply_footer_settings(&settings, cx);
        }
        self
    }

    fn open_repository_views(&self) -> Vec<Entity<RepositoryView>> {
        self.tabs.tabs().iter().filter_map(OpenRepository::view).cloned().collect()
    }

    fn refresh_offline_marks(&self, cx: &mut Context<Self>) {
        for view in self.open_repository_views() {
            view.update(cx, |view, cx| view.refresh_offline_marks(cx));
        }
        if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
            panel.update(cx, |panel, cx| panel.refresh_offline_marks(cx));
        }
    }

    fn show_agent_run(&mut self, run: AgentRunId, cx: &mut Context<Self>) {
        if let Some(agents) = &self.agents {
            agents.update(cx, |view, cx| view.show_run(run, cx));
        }
        self.select_page(ShellPage::Agents, cx);
    }

    fn open_agent_run(&mut self, repository: &Path, run: AgentRunId, cx: &mut Context<Self>) {
        if self.tabs.index_of_path(repository).is_none() {
            return self.report_run_repository_closed(cx);
        }
        self.last_repository = Some(repository.to_path_buf());
        self.sync_agent_repositories(cx);
        self.show_agent_run(run, cx);
    }

    fn close_review(&mut self, key: &TabKey, cx: &mut Context<Self>) {
        let origin = self.review_origins.remove(key);
        self.close_tab_for(key, cx);
        match origin {
            Some(ReviewOrigin::Tab(origin)) => {
                if let Some(index) = self.tabs.index_of(&origin) {
                    self.select_tab(index, cx);
                }
            }
            Some(ReviewOrigin::Page(page)) => self.select_page(page, cx),
            None => {}
        }
    }

    fn apply_submitted_review(
        &self,
        target: &ReviewTarget,
        verdict: ReviewVerdict,
        cx: &mut Context<Self>,
    ) {
        for view in self.open_repository_views() {
            if view.read(cx).is_linked_to_target(target) {
                view.update(cx, |view, cx| view.apply_submitted_review(target.number, verdict, cx));
            }
        }
        if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
            panel.update(cx, |panel, cx| panel.apply_submitted_review(target, verdict, cx));
        }
    }

    fn relink_open_repositories(&self, cx: &mut Context<Self>) {
        for view in self.open_repository_views() {
            view.update(cx, |view, cx| view.provider_accounts_changed(cx));
        }
    }

    fn reload_settings_accounts(&self, cx: &mut Context<Self>) {
        if let Some(settings) = &self.settings {
            settings.update(cx, |settings, cx| settings.reload_accounts(cx));
        }
    }

    fn provider_accounts_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(backend) = self.backend.clone() {
            self.watch_account_hints(&backend, cx);
        }
        self.relink_open_repositories(cx);
        if let Some(forge) = self.forge_clone.clone() {
            forge.update(cx, |forge, cx| forge.refresh_accounts(cx));
        }
        if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
            panel.update(cx, |panel, cx| panel.provider_accounts_changed(cx));
        }
        if let Some(agents) = self.agents.clone() {
            agents.update(cx, |agents, cx| agents.refresh_setup(cx));
        }
    }

    fn apply_settings(&mut self, store: &SqlStore, cx: &mut Context<Self>) {
        let settings = match app_settings(store) {
            Ok(settings) => settings,
            Err(error) => return self.report(copy::SETTINGS_APPLY_FAILED, error, cx),
        };
        theme::apply(&settings.appearance, cx);
        self.apply_footer_settings(&settings, cx);
        let registry = ShortcutRegistry::with_overrides(Platform::current(), &settings.keyboard);
        let rebound = registry.and_then(|registry| {
            let mut bindings = registry.bindings(cx)?;
            bindings.push(quit::binding(quit::quit_keystroke(), cx)?);
            rebind_keys(bindings, cx)?;
            Ok(registry)
        });
        match rebound {
            Ok(registry) => {
                cx.set_global(registry);
                self.footer.update(cx, |_, cx| cx.notify());
                for view in self.tabs.tabs().iter().filter_map(OpenRepository::view) {
                    view.update(cx, |view, cx| {
                        view.set_diff_scope(settings.diff_scope, cx);
                        view.refresh_graph_hover();
                        cx.notify()
                    })
                }
            }
            Err(error) => self.report(copy::SHORTCUTS_BINDINGS_REJECTED, error, cx),
        }
    }

    fn apply_footer_settings(&self, settings: &AppSettings, cx: &mut Context<Self>) {
        let show = settings.performance.show_engine_metrics;
        self.footer.update(cx, |footer, cx| footer.set_show_engine_metrics(show, cx));
    }

    fn zoom(&mut self, zoom: InterfaceZoom, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let jobs = self.dashboard.read(cx).jobs().clone();
        let saving = Arc::clone(&store);
        let write = cx.background_spawn(async move { zoom_interface(&saving, zoom) });
        spawn_tracked_with(
            jobs,
            self.messages.clone(),
            Some(copy::JOB_SAVING_SETTING),
            JobTracking::finished(),
            write,
            cx,
            move |shell, outcome, cx| match outcome {
                Ok(_) => shell.apply_settings(&store, cx),
                Err(error) => shell.report(copy::SETTINGS_WRITE_FAILED, error, cx),
            },
        );
    }

    fn plan_stack(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.repository_view().cloned() else {
            let reason = copy::STACK_PLAN_NO_REPOSITORY.to_owned();
            self.report(copy::STACK_PLAN_NO_REPOSITORY, Error::Validation { reason }, cx);
            return;
        };
        view.update(cx, |view, cx| view.open_stack_plan(cx));
        self.select_page(ShellPage::Workspace, cx);
    }

    fn report(&self, summary: &'static str, error: Error, cx: &mut Context<Self>) {
        let detail = match error.validation_reason() {
            Some(reason) => reason.to_owned(),
            None => error.to_string(),
        };
        self.messages.update(cx, |messages, cx| messages.push(summary, Some(detail), cx));
    }

    fn report_lines(&self, summary: &'static str, lines: &[String], cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            messages.push_lines(MessageSeverity::Error, summary, lines, cx)
        });
    }

    fn refresh_settings_target(&mut self, cx: &mut Context<Self>) {
        let resolved = match (&self.repository_runtime, self.open_path()) {
            (Some(_), Some(path)) if is_remote_path(path) => Ok(RepositoryTarget::Remote),
            (Some(runtime), Some(path)) => {
                runtime.common_directory(path).map(RepositoryTarget::Resolved)
            }
            _ => Ok(RepositoryTarget::None),
        };
        let Some(settings) = &self.settings else {
            return;
        };
        let open = self.open_path().map(Path::to_path_buf);
        let repository = match &resolved {
            Ok(RepositoryTarget::Resolved(_)) => open.clone(),
            _ => None,
        };
        settings.update(cx, |settings, cx| {
            match resolved {
                Ok(target) => settings.set_target(target, cx),
                Err(error) => settings.target_unresolved(open.as_deref(), &error, cx),
            }
            settings.set_repository(repository, cx)
        });
    }

    pub fn open_settings(&mut self, destination: SettingsDestination, cx: &mut Context<Self>) {
        let Some(settings) = &self.settings else {
            let error = Error::Validation { reason: copy::SETTINGS_NOT_ATTACHED.to_owned() };
            return self.report(copy::SETTINGS_UNAVAILABLE, error, cx);
        };
        let settings = settings.clone();
        self.refresh_settings_target(cx);
        settings.update(cx, |settings, cx| settings.open_at(destination, cx));
        self.select_page(ShellPage::Settings, cx);
    }

    fn open_review(&mut self, target: ReviewTarget, cx: &mut Context<Self>) {
        let review = target.key();
        let key = TabKey::Review(review.clone());
        let origin = self.review_origin(&key);
        if let Some(index) = self.tabs.index_of(&key) {
            let Some(view) = self.tabs.get(index).and_then(OpenRepository::review) else {
                let error = Error::Validation { reason: copy::REVIEW_TAB_MISSING.to_owned() };
                return self.report(copy::REVIEW_LOAD_FAILED, error, cx);
            };
            view.update(cx, |view, cx| view.refresh_cached_target(target, cx));
            self.review_origins.extend(origin.map(|origin| (key, origin)));
            return self.select_tab(index, cx);
        }
        let Some(runtime) = self.repository_runtime.clone() else {
            let error = Error::Validation { reason: copy::REVIEW_RUNTIME_UNAVAILABLE.to_owned() };
            return self.report(copy::REVIEW_LOAD_FAILED, error, cx);
        };
        let jobs = self.dashboard.read(cx).jobs().clone();
        let messages = self.messages.clone();
        let label = SharedString::from(target.footer_label());
        let linked_repository = self.repository_of(&target, cx);
        let panes = self.review_panes.clone();
        let view = cx.new(|cx| {
            ReviewView::new(runtime, target, messages, jobs, linked_repository, panes, cx)
        });
        let event_key = key.clone();
        cx.subscribe(&view, move |this, review, event: &ReviewEvent, cx| match event {
            ReviewEvent::Closed => this.close_review(&event_key, cx),
            ReviewEvent::OpenRepository => this.open_repository_picker(cx),
            ReviewEvent::ShowRepository(repository) => this.show_repository(repository, cx),
            ReviewEvent::OpenReview(target) => this.open_review(target.clone(), cx),
            ReviewEvent::StepReview(target) => this.step_review(&event_key, target.clone(), cx),
            ReviewEvent::OpenAgentRun { common, run } => {
                this.open_review_run(common.clone(), *run, cx)
            }
            ReviewEvent::OpenPreview { common, number } => {
                this.preview_review(common.clone(), *number, review.clone(), cx)
            }
            ReviewEvent::Submitted { target, verdict } => {
                this.apply_submitted_review(target, *verdict, cx);
                match this.review_after_submit(cx) {
                    Some(AfterReviewSubmit::OpenNext) => match target.list_neighbour(1) {
                        Some(next) => this.step_review(&event_key, next, cx),
                        None => this.close_review(&event_key, cx),
                    },
                    Some(AfterReviewSubmit::Close) => this.close_review(&event_key, cx),
                    Some(AfterReviewSubmit::KeepOpen) | None => {}
                }
            }
            ReviewEvent::OfflineStateChanged => this.refresh_offline_marks(cx),
        })
        .detach();
        if let Err(error) = self.push_tab(TabBody::Review { key: review, view }, label) {
            return self.report(copy::REVIEW_LOAD_FAILED, error, cx);
        }
        self.review_origins.extend(origin.map(|origin| (key, origin)));
        self.select_page(ShellPage::Workspace, cx);
        self.tab_changed(cx);
    }

    fn review_after_submit(&mut self, cx: &mut Context<Self>) -> Option<AfterReviewSubmit> {
        self.stored_settings(cx).map(|settings| settings.after_review_submit)
    }

    fn stored_diff_scope(&mut self, cx: &mut Context<Self>) -> Option<DiffScope> {
        self.stored_settings(cx).map(|settings| settings.diff_scope)
    }

    fn stored_settings(&mut self, cx: &mut Context<Self>) -> Option<AppSettings> {
        let Some(store) = self.store.clone() else {
            self.report(
                copy::SETTINGS_APPLY_FAILED,
                Error::Validation { reason: copy::SETTINGS_STORE_UNAVAILABLE.to_owned() },
                cx,
            );
            return None;
        };
        match app_settings(&store) {
            Ok(settings) => Some(settings),
            Err(error) => {
                self.report(copy::SETTINGS_APPLY_FAILED, error, cx);
                None
            }
        }
    }

    fn step_review(&mut self, from: &TabKey, target: ReviewTarget, cx: &mut Context<Self>) {
        let next = TabKey::Review(target.key());
        let shown = self.tabs.index_of(&next);
        let slot = self.tabs.index_of(from).filter(|_| shown.is_none());
        match shown {
            Some(index) => self.select_tab(index, cx),
            None => self.open_review(target, cx),
        }
        let Some(opened) = self.tabs.index_of(&next) else {
            self.review_origins.remove(&next);
            return;
        };
        if let Some(slot) = slot {
            self.tabs.move_tab(opened, slot);
        }
        if let Some(origin) = self.review_origins.remove(from) {
            self.review_origins.insert(next, origin);
        }
        self.close_tab_for(from, cx);
    }

    fn preview_review(
        &mut self,
        common: PathBuf,
        number: u64,
        review: Entity<ReviewView>,
        cx: &mut Context<Self>,
    ) {
        self.resolve_repository_tab(
            common,
            copy::REVIEW_PREVIEW_TAB_FAILED,
            move |shell, tab, cx| shell.open_preview_tab(tab, number, &review, cx),
            cx,
        );
    }

    fn resolve_repository_tab(
        &mut self,
        common: PathBuf,
        failure: &'static str,
        apply: impl FnOnce(&mut Self, Option<PathBuf>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.repository_runtime.clone() else {
            return;
        };
        let tabs =
            self.tabs.tabs().iter().filter_map(|tab| tab.path().map(Path::to_path_buf)).collect();
        let jobs = self.dashboard.read(cx).jobs().clone();
        let messages = self.messages.clone();
        let resolving = runtime.review_preview_tab(common, tabs);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_RESOLVING_PREVIEW_TAB, resolving, cx).await;
            if let Some(shell) = this.upgrade() {
                shell.update(cx, |shell, cx| match outcome {
                    Ok(tab) => apply(shell, tab, cx),
                    Err(error) => shell.report(failure, error, cx),
                });
            }
        })
        .detach();
    }

    fn open_review_run(&mut self, common: PathBuf, run: AgentRunId, cx: &mut Context<Self>) {
        self.resolve_repository_tab(
            common,
            copy::REVIEW_RUN_OPEN_FAILED,
            move |shell, tab, cx| match tab {
                Some(tab) => shell.open_agent_run(&tab, run, cx),
                None => shell.report_run_repository_closed(cx),
            },
            cx,
        );
    }

    fn report_run_repository_closed(&self, cx: &mut Context<Self>) {
        let error = Error::Validation { reason: copy::REVIEW_RUN_REPOSITORY_CLOSED.to_owned() };
        self.report(copy::REVIEW_RUN_OPEN_FAILED, error, cx);
    }

    fn open_preview_tab(
        &mut self,
        tab: Option<PathBuf>,
        number: u64,
        review: &Entity<ReviewView>,
        cx: &mut Context<Self>,
    ) {
        let found = tab.and_then(|path| self.tabs.index_of_path(&path).map(|index| (path, index)));
        let Some((path, index)) = found else {
            return self.messages.update(cx, |messages, cx| {
                messages.push(copy::REVIEW_PREVIEW_REPOSITORY_CLOSED, None, cx)
            });
        };
        if self.tabs.get(index).is_some_and(|tab| tab.view().is_none()) {
            let previous = self.tabs.active_index();
            self.open_repository(path, cx);
            if let Some(previous) = previous
                && self.tabs.activate(previous)
            {
                self.tab_changed(cx);
            }
        }
        if let Some(view) = self.tabs.get(index).and_then(OpenRepository::view).cloned() {
            view.update(cx, |view, cx| view.open_preview(number, cx));
            review.update(cx, |review, cx| review.attach_repository(view, cx));
        }
    }

    fn prepare_worktree_run(&mut self, base: TaskBase, cx: &mut Context<Self>) {
        if let Some(agents) = &self.agents {
            agents.update(cx, |view, cx| view.prepare_task(base, cx));
        }
        self.select_page(ShellPage::Agents, cx);
    }

    fn prepare_agent_flow(&mut self, draft: RunDraft, cx: &mut Context<Self>) {
        if let Some(agents) = &self.agents {
            agents.update(cx, |view, cx| view.prepare_run(draft, cx));
        }
        self.select_page(ShellPage::Agents, cx);
    }

    fn update_pull_requests(
        &mut self,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut PullRequestPanel, &mut Context<PullRequestPanel>),
    ) {
        self.select_page(ShellPage::PullRequests, cx);
        if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
            panel.update(cx, apply);
        }
    }

    fn select_page(&mut self, page: ShellPage, cx: &mut Context<Self>) {
        if page != ShellPage::Settings {
            self.history.record(page);
        }
        self.navigation.select(page);
        self.dismiss_ticket_cards(cx);
        self.show_page(cx);
        self.cancel_review_open_away_from(page, cx);
        self.persist_shown_page(cx);
        if page == ShellPage::PullRequests {
            self.load_local_pull_requests(cx);
        }
    }

    fn load_local_pull_requests(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.repository_runtime.clone() else {
            return;
        };
        self.local_pull_requests_generation += 1;
        let generation = self.local_pull_requests_generation;
        let mut seen = HashSet::new();
        let mut failures = Vec::new();
        let loads: Vec<_> = self
            .repository_tabs()
            .filter(|(open, _)| open.view().is_some())
            .filter(|(_, path)| {
                if path.to_str().is_some_and(is_remote_endpoint) {
                    return seen.insert(path.to_path_buf());
                }
                match runtime.common_directory(path) {
                    Ok(common) => seen.insert(common),
                    Err(error) => {
                        failures.push(error);
                        false
                    }
                }
            })
            .map(|(open, path)| {
                let load = runtime.repository_pull_requests(path.to_path_buf(), None);
                (path.to_path_buf(), open.label.to_string(), load)
            })
            .collect();
        let work = async move {
            let mut groups = Vec::new();
            for (path, label, load) in loads {
                match load.await {
                    Ok(loaded) => {
                        failures.extend(local_listing_error(&loaded));
                        groups.extend(LocalPullRequestGroup::of(path, label, &loaded));
                    }
                    Err(error) => failures.push(error),
                }
            }
            Ok((groups, failures))
        };
        let jobs = self.dashboard.read(cx).jobs().clone();
        let messages = self.messages.clone();
        spawn_tracked_with(
            jobs,
            messages,
            Some(copy::JOB_LOADING_LOCAL_PRS),
            JobTracking::routine(),
            work,
            cx,
            move |shell, outcome, cx| {
                if shell.local_pull_requests_generation != generation {
                    return;
                }
                let (groups, failures) = match outcome {
                    Ok(loaded) => loaded,
                    Err(error) => return shell.report(copy::PR_LOCAL_LOAD_FAILED, error, cx),
                };
                for error in failures {
                    shell.report(copy::PR_LOCAL_LOAD_FAILED, error, cx);
                }
                match shell.dashboard.read(cx).pull_request_panel().cloned() {
                    Some(panel) => {
                        panel.update(cx, |panel, cx| panel.set_local_pull_requests(groups, cx))
                    }
                    None => {
                        let reason = copy::PR_LOCAL_PANEL_MISSING.to_owned();
                        shell.report(copy::PR_LOCAL_LOAD_FAILED, Error::Validation { reason }, cx)
                    }
                }
            },
        );
    }

    fn repository_of(&self, target: &ReviewTarget, cx: &App) -> Option<Entity<RepositoryView>> {
        self.open_repository_views()
            .into_iter()
            .find(|view| view.read(cx).is_linked_to_target(target))
    }

    fn open_issue(&mut self, request: &IssueRequested, cx: &mut Context<Self>) {
        let Some(view) = self.repository_of(&request.target, cx) else {
            let error = Error::Validation { reason: copy::PR_ISSUE_REPOSITORY_CLOSED.to_owned() };
            return self.report(copy::PR_ISSUE_OPEN_FAILED, error, cx);
        };
        self.show_repository(&view, cx);
        view.update(cx, |view, cx| {
            view.open_issue(&request.key, IssueClick::Navigate, Point::default(), cx)
        });
    }

    fn open_local_pull_request(&mut self, path: &Path, id: String, cx: &mut Context<Self>) {
        let opened = self.tabs.index_of_path(path).and_then(|index| {
            self.tabs.get(index).and_then(OpenRepository::view).cloned().map(|view| (index, view))
        });
        let Some((index, view)) = opened else {
            let error = Error::Validation { reason: copy::PR_LOCAL_REPOSITORY_CLOSED.to_owned() };
            return self.report(copy::PR_LOCAL_LOAD_FAILED, error, cx);
        };
        self.select_tab(index, cx);
        view.update(cx, |view, cx| view.open_local_review(id, cx));
    }

    fn keeps_conflict_choices(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        let refused = self
            .tabs
            .get(index)
            .and_then(OpenRepository::view)
            .cloned()
            .is_some_and(|view| !view.update(cx, RepositoryView::guard_conflicts_choices));
        if refused {
            self.select_tab(index, cx);
        }
        refused
    }

    fn quit_or_ask(&mut self, cx: &mut Context<Self>) {
        let open = self.tabs.tabs().len();
        if !(0..open).any(|index| self.keeps_conflict_choices(index, cx)) {
            cx.propagate();
        }
    }

    fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.keeps_conflict_choices(index, cx) {
            return;
        }
        self.retire_tab_messages(index, cx);
        let Some(closed) = self.tabs.close(index) else {
            return;
        };
        self.review_origins.remove(&closed.key());
        self.foreign_active = None;
        if self.tabs.is_empty() {
            self.history.forget(ShellPage::Workspace);
            self.history.record(ShellPage::Dashboard);
            self.navigation.reveal(ShellPage::Dashboard);
            self.sync_dashboard_refresh(cx);
        }
        self.tab_changed(cx);
    }

    fn move_active_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.navigation.page() != ShellPage::Workspace {
            return;
        }
        if self.tabs.move_active(delta) {
            self.tab_changed(cx);
        }
    }

    fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        if self.navigation.page() != ShellPage::Workspace {
            return;
        }
        if let Some(index) = self.tabs.active_index() {
            self.close_tab(index, cx);
        }
    }

    fn repository_opening(&self, cx: &Context<Self>) -> bool {
        self.dashboard.read(cx).is_opening()
    }

    fn remove_unavailable(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let shell = cx.entity().downgrade();
        self.dashboard.update(cx, |dashboard, cx| {
            dashboard.remove_recent_then(
                path.display().to_string(),
                move |cx| {
                    if let Some(shell) = shell.upgrade() {
                        shell.update(cx, |shell, cx| {
                            shell.close_tab_for(&TabKey::Repository(path), cx)
                        });
                    }
                },
                cx,
            )
        });
    }

    fn close_tab_for(&mut self, key: &TabKey, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.index_of(key) {
            self.close_tab(index, cx);
        }
    }

    fn tab_of_view(&self, view: EntityId) -> Option<usize> {
        self.tabs
            .tabs()
            .iter()
            .position(|open| open.view().is_some_and(|candidate| candidate.entity_id() == view))
    }

    fn close_view(&mut self, view: EntityId, cx: &mut Context<Self>) {
        if let Some(index) = self.tab_of_view(view) {
            self.close_tab(index, cx);
        }
    }

    fn show_repository(&mut self, repository: &Entity<RepositoryView>, cx: &mut Context<Self>) {
        let shown = self.tabs.tabs().iter().position(|tab| tab.view() == Some(repository));
        if let Some(index) = shown {
            self.select_tab(index, cx);
        }
    }

    fn select_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.tabs.activate(index) {
            self.foreign_active = None;
            self.select_page(ShellPage::Workspace, cx);
            self.tab_changed(cx);
        }
    }

    fn dismiss_ticket_cards(&self, cx: &mut Context<Self>) {
        for view in self.open_repository_views() {
            view.update(cx, |view, cx| view.dismiss_ticket_card(cx));
        }
        for review in self.tabs.tabs().iter().filter_map(OpenRepository::review) {
            review.update(cx, |review, _| review.release_escape_watch());
        }
    }

    fn attach_reviews(&self, cx: &mut Context<Self>) {
        let repositories = self.open_repository_views();
        for review in self.tabs.tabs().iter().filter_map(OpenRepository::review) {
            let linked = review.read(cx).unattached_target().and_then(|target| {
                repositories.iter().find(|view| view.read(cx).is_linked_to_target(target))
            });
            if let Some(repository) = linked.cloned() {
                review.update(cx, |review, cx| review.attach_repository(repository, cx));
            }
        }
    }

    fn tab_changed(&mut self, cx: &mut Context<Self>) {
        self.dismiss_ticket_cards(cx);
        self.attach_reviews(cx);
        self.show_tabs(cx);
        self.persist_tabs(cx);
    }

    fn report_host_lookups(&mut self, cx: &mut Context<Self>) {
        let remote = self.remote_runtime();
        let mut lookups: Vec<(String, Option<String>)> = Vec::new();
        for open in self.tabs.tabs() {
            tab_status(open, remote.as_deref(), &self.remote_health, |endpoint, host| {
                let failure = host
                    .as_ref()
                    .err()
                    .filter(|error| !matches!(error, Error::RemoteSessionUnavailable))
                    .map(ToString::to_string);
                lookups.push((endpoint.to_owned(), failure));
            });
        }
        for (endpoint, failure) in lookups {
            match failure {
                Some(detail) if self.host_lookup_reports.first_report(&endpoint, &detail) => {
                    self.messages.update(cx, |messages, cx| {
                        messages.push(copy::TAB_HOST_LOOKUP_FAILED, Some(detail), cx)
                    });
                }
                Some(_) => {}
                None => self.host_lookup_reports.recovered(&endpoint),
            }
        }
    }

    fn show_tabs(&mut self, cx: &mut Context<Self>) {
        self.tab_drag = None;
        self.last_repository = self.shown_repository().map(|(_, path)| path.to_path_buf());
        let open = self.repository_tabs().map(|(_, path)| path.to_path_buf()).collect();
        self.dashboard.update(cx, |dashboard, cx| dashboard.set_open_tabs(open, cx));
        self.sync_agent_repositories(cx);
        self.report_host_lookups(cx);
        self.build_active_view(cx);
        self.refresh_settings_target(cx);
        self.show_page(cx);
    }

    fn review_origin(&self, key: &TabKey) -> Option<ReviewOrigin> {
        if self.navigation.page() != ShellPage::Workspace {
            return Some(ReviewOrigin::Page(self.navigation.page()));
        }
        let active = self.tabs.active().map(TabEntry::key).filter(|active| active != key)?;
        Some(ReviewOrigin::Tab(active))
    }

    fn repository_tabs(&self) -> impl Iterator<Item = (&OpenRepository, &Path)> {
        self.tabs.tabs().iter().filter_map(|tab| tab.path().map(|path| (tab, path)))
    }

    fn shown_repository(&self) -> Option<(&OpenRepository, &Path)> {
        let last = self.last_repository.as_deref();
        let active = self.tabs.active().and_then(|open| open.path().map(|path| (open, path)));
        active.or_else(|| self.repository_tabs().find(|(_, path)| Some(*path) == last))
    }

    fn sync_agent_repositories(&mut self, cx: &mut Context<Self>) {
        let Some(agents) = &self.agents else {
            return;
        };
        let choices = self
            .repository_tabs()
            .map(|(tab, path)| RepositoryChoice {
                path: path.to_path_buf(),
                label: tab.label.to_string(),
            })
            .collect();
        let active = self.shown_repository().map(|(_, path)| path.to_path_buf());
        agents.update(cx, |view, cx| view.set_repositories(choices, active.as_deref(), cx));
    }

    fn build_active_view(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.repository_runtime.clone() else {
            return;
        };
        let Some(TabBody::Repository { path, content: TabContent::Deferred }) =
            self.tabs.active().map(|open| &open.body)
        else {
            return;
        };
        let path = path.clone();
        let display = match repository_display(&path, runtime.remote().map(|remote| &**remote)) {
            Ok(display) => display,
            Err(error) => return self.report(copy::OPEN_FAILED, error, cx),
        };
        let view = self.build_view(runtime, path, display, cx);
        if let Some(TabBody::Repository { content, .. }) =
            self.tabs.active_mut().map(|open| &mut open.body)
        {
            *content = TabContent::Open(view);
        }
    }

    fn sync_footer_review(&self, cx: &mut Context<Self>) {
        let label = match self.navigation.page() {
            ShellPage::Workspace => self.tabs.active().and_then(|open| match open.review() {
                Some(_) => Some(open.label.clone()),
                None => open.view().and_then(|view| view.read(cx).review_label()),
            }),
            ShellPage::Dashboard
            | ShellPage::PullRequests
            | ShellPage::Agents
            | ShellPage::Settings => None,
        };
        let repository = match self.navigation.page() {
            ShellPage::Workspace => self
                .tabs
                .active()
                .and_then(OpenRepository::view)
                .map(|view| view.read(cx).footer_label()),
            _ => None,
        };
        let branch = self
            .tabs
            .active()
            .and_then(OpenRepository::view)
            .and_then(|view| view.read(cx).footer_branch(cx));
        self.footer.update(cx, |footer, cx| {
            footer.set_branch(branch, cx);
            footer.set_review_label(label, cx);
            footer.set_repository(repository, cx);
        });
    }

    fn push_tab(&mut self, body: TabBody, label: SharedString) -> Result<(), Error> {
        let surface = WORKSPACE_TAB_SURFACE.to_owned();
        self.fresh_tab_id()
            .map(|id| self.tabs.open(OpenRepository { body, reconnect: None, label, id, surface }))
    }

    fn fresh_tab_id(&self) -> Result<String, Error> {
        let highest = self
            .tabs
            .tabs()
            .iter()
            .map(|open| open.id.as_str())
            .chain(self.foreign.iter().map(|(_, tab)| tab.id.as_str()))
            .filter_map(|id| id.strip_prefix(TAB_ID_PREFIX)?.parse::<u64>().ok())
            .fold(0, u64::max);
        let next = highest
            .checked_add(1)
            .ok_or_else(|| Error::Validation { reason: copy::TAB_ID_EXHAUSTED.to_owned() })?;
        Ok(format!("{TAB_ID_PREFIX}{next}"))
    }

    fn session_snapshot(&self) -> Result<WorkspaceSession, Error> {
        let mut tabs = self
            .repository_tabs()
            .map(|(open, path)| {
                Ok(WorkspaceTab {
                    id: open.id.clone(),
                    title: open.label.to_string(),
                    repository_path: Some(match &open.reconnect {
                        Some(reconnect) => reconnect.clone(),
                        None => path_text(path)?.to_owned(),
                    }),
                    surface: open.surface.clone(),
                    review: None,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let shown_active = self.shown_repository().map(|(open, _)| open.id.clone());
        for (position, tab) in &self.foreign {
            tabs.insert((*position).min(tabs.len()), tab.clone());
        }
        let shown_active = shown_active.filter(|_| !self.on_dashboard());
        let active_tab_id = self.foreign_active.clone().or(shown_active);
        Ok(WorkspaceSession { tabs, active_tab_id })
    }

    fn on_dashboard(&self) -> bool {
        self.navigation.underlying() == ShellPage::Dashboard
    }

    fn persist_shown_page(&mut self, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() && self.on_dashboard() != self.saved_on_dashboard {
            self.persist_tabs(cx);
        }
    }

    fn persist_tabs(&mut self, cx: &mut Context<Self>) {
        self.saved_on_dashboard = self.on_dashboard();
        let Some(store) = self.store.clone() else {
            return;
        };
        let written =
            self.session_snapshot().and_then(|session| put_workspace_session(&store, &session));
        match written {
            Ok(()) => self.session_save_failed = false,
            Err(error) => {
                if !std::mem::replace(&mut self.session_save_failed, true) {
                    self.report(copy::TAB_SESSION_SAVE_FAILED, error, cx);
                }
            }
        }
    }

    pub fn restore_tabs(&mut self, cx: &mut Context<Self>) {
        let (Some(store), Some(runtime)) = (self.store.clone(), self.repository_runtime.clone())
        else {
            return;
        };
        let restore = app_settings(&store)
            .map(|settings| settings.general.restore_session_on_launch)
            .and_then(|enabled| if enabled { get_workspace_session(&store) } else { Ok(None) });
        match restore {
            Ok(Some(session)) => self.adopt_session(session, cx),
            Ok(None) => {}
            Err(error) => self.report(copy::TAB_SESSION_RESTORE_FAILED, error, cx),
        }
        self.restore_grants(runtime, cx);
    }

    fn restore_grants(&mut self, runtime: RepositoryRuntime, cx: &mut Context<Self>) {
        let jobs = self.dashboard.read(cx).jobs().clone();
        let restoring = runtime.restore_grants();
        spawn_tracked_with(
            jobs,
            self.messages.clone(),
            Some(copy::JOB_RESTORING_ACCESS),
            JobTracking::finished(),
            restoring,
            cx,
            move |shell, outcome, cx| shell.grants_restored(&runtime, outcome, cx),
        );
    }

    fn grants_restored(
        &mut self,
        runtime: &RepositoryRuntime,
        outcome: Result<(), Error>,
        cx: &mut Context<Self>,
    ) {
        let granted = match outcome {
            Ok(()) => true,
            Err(error) => {
                self.report(copy::GRANT_RESTORE_FAILED, error, cx);
                false
            }
        };
        let mut failures = Vec::new();
        for open in self.tabs.iter_mut() {
            if let TabBody::Repository { path, content } = &mut open.body
                && matches!(content, TabContent::Restoring)
            {
                *content = match granted.then(|| runtime.common_directory(path)) {
                    Some(Ok(_)) => TabContent::Deferred,
                    Some(Err(error)) => {
                        failures.push(format!("{}: {error}", path.display()));
                        TabContent::Unavailable(unavailable_reason(&error), None)
                    }
                    None => TabContent::Unavailable(None, None),
                };
            }
        }
        if !failures.is_empty() {
            self.report_lines(copy::TAB_RESTORE_UNAVAILABLE, &failures, cx);
        }
        self.show_tabs(cx);
    }

    fn adopt_session(&mut self, session: WorkspaceSession, cx: &mut Context<Self>) {
        let WorkspaceSession { tabs, active_tab_id } = session;
        let active_id = match active_tab_id {
            Some(id) if tabs.iter().any(|tab| tab.id == id) => Some(id),
            Some(_) => tabs.first().map(|tab| tab.id.clone()),
            None => None,
        };
        let mut active_shown = None;
        let mut refused = Vec::new();
        let remote = self.remote_runtime();
        for (position, tab) in tabs.into_iter().enumerate() {
            let shown = match shown_repository(&tab, remote.as_deref()) {
                Ok(shown) => shown,
                Err(error) => {
                    refused.push(format!("{}: {error}", tab.id));
                    None
                }
            };
            match shown.filter(|(path, _)| self.tabs.index_of_path(path).is_none()) {
                Some((path, label)) => {
                    if active_id.as_deref() == Some(tab.id.as_str()) {
                        active_shown = Some(self.tabs.len());
                    }
                    self.tabs.open(OpenRepository {
                        body: TabBody::Repository { path, content: TabContent::Restoring },
                        reconnect: None,
                        label,
                        id: tab.id,
                        surface: tab.surface,
                    });
                }
                None => self.foreign.push((position, tab)),
            }
        }
        match active_shown {
            Some(index) => {
                self.tabs.activate(index);
                self.navigation.reveal(ShellPage::Workspace);
                self.history.record(ShellPage::Workspace);
            }
            None => {
                self.tabs.activate(0);
                self.foreign_active = active_id;
                self.navigation.reveal(ShellPage::Dashboard);
                self.saved_on_dashboard = true;
            }
        }
        if !refused.is_empty() {
            self.report_lines(copy::TAB_RESTORE_UNSUPPORTED, &refused, cx);
        }
        self.show_tabs(cx);
    }

    fn begin_tab_drag(&mut self, index: usize, event: &MouseDownEvent) {
        self.tab_pointer = (f32::from(event.position.x), f32::from(event.position.y));
        let rects: Vec<TabRect<usize>> = self
            .tab_scroll
            .tab_rects()
            .iter()
            .enumerate()
            .map(|(key, bounds)| TabRect {
                key,
                left: f32::from(bounds.origin.x),
                width: f32::from(bounds.size.width),
            })
            .collect();
        self.tab_drag = (rects.len() == self.tabs.len() && index < rects.len()).then(|| {
            TabDrag::begin(
                index,
                f32::from(event.position.x) - self.tab_scroll.offset_x(),
                f32::from(event.position.y),
                rects,
                theme::SPACE_8_PX,
            )
        });
    }

    fn cancel_tab_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.tab_drag.as_mut() {
            drag.cancel();
            cx.notify();
        }
    }

    fn automatic_fetch_tick(
        &mut self,
        settings: shared_errors::Result<AppSettings>,
        cx: &mut Context<Self>,
    ) {
        let settings = match settings {
            Ok(settings) => {
                self.automatic_fetch_settings_failed = false;
                settings
            }
            Err(error) => {
                if !std::mem::replace(&mut self.automatic_fetch_settings_failed, true) {
                    self.report(copy::SETTINGS_APPLY_FAILED, error, cx);
                }
                return;
            }
        };
        self.sync_footer_review(cx);
        let views = self.open_repository_views();
        for view in &views {
            view.update(cx, |view, cx| view.refresh_fetch_status(cx));
        }
        let live: Vec<_> =
            views.iter().flat_map(|view| view.read(cx).automatic_fetch_remotes()).collect();
        let now = crate::model::times::epoch_seconds(std::time::SystemTime::now());
        let open_tabs: Vec<_> = live.iter().map(|(common, _)| common.clone()).collect();
        let active = (self.navigation.underlying() == ShellPage::Workspace)
            .then(|| self.repository_view().map(|view| view.read(cx).automatic_fetch_remotes()))
            .flatten()
            .and_then(|remotes| remotes.into_iter().next().map(|(common, _)| common));
        let history = cx.default_global::<crate::model::FetchHistory>();
        history.0.retain(|key, state| {
            state.blocked || state.running || state.refused.is_some() || live.contains(key)
        });
        for key in &live {
            history.0.entry(key.clone()).or_default();
        }
        let remotes: Vec<_> = history
            .0
            .iter()
            .filter(|(key, state)| state.running || live.contains(key))
            .map(|((path, remote), state)| (path.clone(), remote.clone(), state.clone()))
            .collect();
        if let Some(index) = workspace_runtime::automatic_fetch::next_fetch(
            now,
            &settings.automatic_fetch,
            &remotes,
            active.as_deref(),
            &open_tabs,
        ) {
            let (path, remote, _) = &remotes[index];
            let key = (path.clone(), remote.clone());
            if let Some(view) = views
                .into_iter()
                .find(|view| view.read(cx).automatic_fetch_remotes().contains(&key))
            {
                view.update(cx, |view, cx| {
                    view.start_automatic_fetch(key, settings.automatic_fetch.prune, cx)
                });
            }
        }
    }

    fn observe_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.window_observers.is_some() {
            return;
        }
        let resized = cx.observe_window_bounds(window, |this, _, cx| {
            this.cancel_tab_drag(cx);
            this.tab_scroll.reveal_active_again();
            cx.notify();
        });
        let deactivated = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.cancel_tab_drag(cx);
            } else if let Some(view) = this.shown_repository_view().cloned() {
                view.update(cx, |view, cx| view.refresh_pull_requests_on_focus(cx));
            }
        });
        let focus_lost = cx.on_focus_lost(window, |this, window, cx| {
            window.focus(&this.root_focus, cx);
        });
        self.window_observers = Some((resized, deactivated, focus_lost));
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(theme::REPO_PR_AUTO_SYNC_INTERVAL).await;
                let Some(shell) = this.upgrade() else {
                    return;
                };
                shell.update(cx, |shell, cx| {
                    if let Some(view) = shell.shown_repository_view().cloned() {
                        view.update(cx, |view, cx| view.sync_pull_requests_quietly(cx));
                    }
                });
            }
        })
        .detach();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(theme::AUTOMATIC_FETCH_TICK_INTERVAL).await;
                let Some(shell) = this.upgrade() else {
                    return;
                };
                let (state, store) = shell.read_with(cx, |shell, cx| {
                    let state =
                        shell.settings.as_ref().map(|view| view.read(cx).model().state().clone());
                    (state, shell.store.clone())
                });
                let settings = cx
                    .background_spawn(async move {
                        if let Some(crate::model::SettingsState::Loaded(document)) = state {
                            return document.app_settings();
                        }
                        let store = store.ok_or_else(|| Error::Validation {
                            reason: copy::SETTINGS_STORE_UNAVAILABLE.to_owned(),
                        })?;
                        app_settings(&store)
                    })
                    .await;
                shell.update(cx, |shell, cx| shell.automatic_fetch_tick(settings, cx));
            }
        })
        .detach();
    }

    fn tab_pointer_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.tab_drag.as_mut() else {
            return;
        };
        if event.pressed_button == Some(MouseButton::Left) {
            self.tab_pointer = (f32::from(event.position.x), f32::from(event.position.y));
            drag.pointer_moved(self.tab_pointer.0 - self.tab_scroll.offset_x(), self.tab_pointer.1);
        } else {
            self.tab_drag = None;
        }
        cx.notify();
    }

    fn tab_drag_finished(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.tab_drag.take() else {
            return;
        };
        match drag.finish() {
            Some(drop) if self.tabs.move_tab(drop.id, drop.to_index) => self.tab_changed(cx),
            _ => cx.notify(),
        }
    }

    fn open_repository_picker(&mut self, cx: &mut Context<Self>) {
        if self.repository_opening(cx) {
            return;
        }
        self.dashboard.update(cx, |dashboard, cx| dashboard.pick_and_open(cx));
    }

    fn chrome_action(&mut self, action: ChromeAction, cx: &mut Context<Self>) {
        let tab_drag_owns_pointer = self.tab_drag.as_ref().is_some_and(TabDrag::owns_pointer);
        if tab_drag_owns_pointer
            && matches!(action, ChromeAction::SelectTab(_) | ChromeAction::CloseTab(_))
        {
            return;
        }
        if matches!(action, ChromeAction::SelectTab(_) | ChromeAction::Select(_)) {
            self.tab_scroll.reveal_active_again();
        }
        let was_open = std::mem::take(&mut self.tab_menu_open);
        let source_was_open = std::mem::take(&mut self.source_menu_open);
        let account_was_open = std::mem::take(&mut self.account_menu_open);
        match action {
            ChromeAction::Select(ShellPage::Settings) => {
                self.run_action(PaletteAction::Settings, cx)
            }
            ChromeAction::Select(page) => self.select_page(page, cx),
            ChromeAction::SelectTab(index) => self.select_tab(index, cx),
            ChromeAction::CloseTab(index) => self.close_tab(index, cx),
            ChromeAction::Back => self.travel(ShellHistory::back, cx),
            ChromeAction::Forward => self.travel(ShellHistory::forward, cx),
            ChromeAction::OpenRepository => self.open_repository_picker(cx),
            ChromeAction::ToggleTabMenu => self.tab_menu_open = !was_open,
            ChromeAction::DismissTabMenu
            | ChromeAction::DismissSourceMenu
            | ChromeAction::DismissAccountMenu => {}
            ChromeAction::ToggleAccountMenu => self.account_menu_open = !account_was_open,
            ChromeAction::ManageAccounts => {
                self.open_settings(SettingsDestination::Managed(ManagedPage::GitAccounts), cx)
            }
            ChromeAction::ToggleSourceMenu => self.source_menu_open = !source_was_open,
            ChromeAction::OpenRemoteConnect => self.open_source_dialog(SourceKind::Remote, cx),
            ChromeAction::OpenClone => self.open_source_dialog(SourceKind::Clone, cx),
            ChromeAction::OpenForgeClone => self.open_forge_clone(None, cx),
            ChromeAction::OpenFeedback => {
                self.feedback.update(cx, |feedback, cx| feedback.show(cx))
            }
        }
        cx.notify();
    }

    fn close_chrome_menus(&mut self) -> bool {
        let was_open = self.tab_menu_open || self.source_menu_open || self.account_menu_open;
        self.tab_menu_open = false;
        self.source_menu_open = false;
        self.account_menu_open = false;
        was_open
    }

    fn open_source_dialog(&mut self, kind: SourceKind, cx: &mut Context<Self>) {
        self.return_to_clone = false;
        self.sessions_error_reported = false;
        let mut seed = None;
        if kind == SourceKind::Remote {
            let scan = self.dashboard.read(cx).last_remote_recent();
            seed = scan.target;
            for (path, error) in scan.malformed {
                self.report_remote_recent(path, error.to_string(), cx);
            }
        }
        let mut form = SourceForm::new(kind);
        if let Some(recent) = &seed {
            form.preselect(recent);
        }
        if kind == SourceKind::Clone {
            match default_clone_folder(self.last_clone_folder.as_deref()) {
                Ok(folder) => form.set_text(SourceField::Destination, folder),
                Err(error) => self.report(copy::CLONE_TITLE, error, cx),
            }
        }
        self.source_dialog = Some(form);
        self.focus_source = true;
        if kind == SourceKind::Remote {
            self.load_hosts(cx);
            self.resolve_ssh_user(cx);
        }
    }

    fn open_forge_clone(&mut self, wizard: Option<WizardStep>, cx: &mut Context<Self>) {
        let Some(runtime) = self.repository_runtime.clone() else {
            let error = Error::Validation { reason: copy::FORGE_RUNTIME_UNAVAILABLE.to_owned() };
            return self.report(copy::FORGE_TITLE, error, cx);
        };
        let folder = match default_clone_folder(self.last_clone_folder.as_deref()) {
            Ok(folder) => folder,
            Err(error) => return self.report(copy::FORGE_TITLE, error, cx),
        };
        let jobs = self.dashboard.read(cx).jobs().clone();
        let messages = self.messages.clone();
        let view = cx.new(|cx| ForgeCloneView::new(runtime, jobs, messages, wizard, folder, cx));
        cx.subscribe(&view, |this, _, event: &ForgeCloneEvent, cx| match event {
            ForgeCloneEvent::Close => this.forge_clone = None,
            ForgeCloneEvent::ConnectAccount => {
                this.forge_clone = None;
                this.open_settings(SettingsDestination::Managed(ManagedPage::GitAccounts), cx)
            }
            ForgeCloneEvent::Clone { requests, folder } => {
                this.last_clone_folder = Some(folder.clone());
                for request in requests {
                    this.dashboard.update(cx, |dashboard, cx| {
                        dashboard.clone_repository(request.clone(), cx)
                    });
                }
            }
        })
        .detach();
        self.forge_clone = Some(view);
        self.focus_source = true;
        cx.notify();
    }

    fn first_run_wizard(&mut self, runtime: &RepositoryRuntime, cx: &mut Context<Self>) {
        let accounts = runtime.provider_accounts();
        let jobs = self.dashboard.read(cx).jobs().clone();
        spawn_tracked_with(
            jobs,
            self.messages.clone(),
            Some(copy::JOB_LOADING_ACCOUNTS),
            JobTracking::routine(),
            accounts,
            cx,
            |this, outcome, cx| {
                this.first_run = match outcome {
                    Ok(loaded) => {
                        let unconnected =
                            loaded.accounts.is_empty() && loaded.unavailable.is_empty();
                        for failure in loaded.unavailable {
                            this.report(copy::ACCOUNTS_LOAD_FAILED, failure.error, cx);
                        }
                        if unconnected { FirstRun::AwaitingRecents } else { FirstRun::Done }
                    }
                    Err(error) => {
                        this.report(copy::ACCOUNTS_LOAD_FAILED, error, cx);
                        FirstRun::Done
                    }
                };
                this.settle_first_run(cx);
            },
        );
    }

    fn settle_first_run(&mut self, cx: &mut Context<Self>) {
        let dashboard = self.dashboard.read(cx);
        if self.first_run != FirstRun::AwaitingRecents || !dashboard.recents_settled() {
            return;
        }
        self.first_run = FirstRun::Done;
        if dashboard.every_recent().is_empty() {
            self.open_forge_clone(Some(WizardStep::Welcome), cx)
        }
    }

    fn refresh_remote_endpoint(&mut self, preferred: Option<&str>, cx: &mut Context<Self>) {
        let Some(remote) = self.remote_runtime() else {
            if !std::mem::replace(&mut self.sessions_error_reported, true) {
                self.report(copy::REMOTE_SESSIONS_FAILED, Error::RemoteSessionUnavailable, cx);
            }
            return;
        };
        match (remote.sessions_provider())() {
            Ok((sessions, _)) => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.set_remote_endpoints(
                        sessions.live_endpoints.into_iter().collect(),
                        preferred,
                    );
                }
            }
            Err(error) => self.report(copy::REMOTE_SESSIONS_FAILED, error, cx),
        }
    }

    fn close_source_dialog(&mut self) {
        self.source_dialog = None;
        self.return_to_clone = false;
    }

    fn connect_remote_from_clone(&mut self, cx: &mut Context<Self>) {
        self.open_source_dialog(SourceKind::Remote, cx);
        self.return_to_clone = true;
    }

    fn return_to_clone_dialog(&mut self, connected: &Path, cx: &mut Context<Self>) {
        self.open_source_dialog(SourceKind::Clone, cx);
        if let Some(form) = self.source_dialog.as_mut() {
            form.select_target(CloneTarget::Remote);
        }
        self.refresh_remote_endpoint(connected.to_str(), cx);
    }

    fn start_remote_clone(
        &mut self,
        endpoint: String,
        request: RemoteCloneRequest,
        cx: &mut Context<Self>,
    ) -> Result<(), Error> {
        let remote = self.remote_runtime().ok_or(Error::RemoteSessionUnavailable)?;
        self.dashboard
            .update(cx, |dashboard, cx| dashboard.clone_remote(remote, endpoint, request, cx));
        Ok(())
    }

    fn remote_runtime(&self) -> Option<Arc<RemoteRuntime>> {
        self.repository_runtime.as_ref().and_then(RepositoryRuntime::remote).cloned()
    }

    fn spawn_remote_job<T: 'static>(
        &self,
        label: &'static str,
        failure: &'static str,
        work: impl Future<Output = Result<T, Error>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let messages = self.messages.clone();
        let jobs = self.dashboard.read(cx).jobs().clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            match track(&jobs, &messages, label, work, cx).await {
                Ok(value) => {
                    if let Some(shell) = this.upgrade() {
                        shell.update(cx, |shell, cx| apply(shell, value, cx));
                    }
                }
                Err(error) => deliver_from_task(&messages, failure, Some(error.to_string()), cx),
            }
        })
        .detach();
    }

    fn load_hosts(&mut self, cx: &mut Context<Self>) {
        let Some(remote) = self.remote_runtime() else {
            return;
        };
        let listing = remote.ssh_config_hosts();
        self.spawn_remote_job(
            copy::JOB_LISTING_HOSTS,
            copy::REMOTE_HOSTS_FAILED,
            listing,
            cx,
            |shell, listed, cx| shell.hosts_listed(listed.hosts, cx),
        );
    }

    fn hosts_listed(&mut self, hosts: Vec<SshConfigHost>, cx: &mut Context<Self>) {
        if let Some(form) =
            self.source_dialog.as_mut().filter(|form| form.kind() == SourceKind::Remote)
        {
            form.set_hosts(hosts);
        }
        cx.notify();
    }

    fn list_directory(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(form) = self.source_dialog.as_mut() else {
            return;
        };
        let request = form.directory_request(&path);
        let generation = form.begin_listing();
        self.fetch_listing(generation, request, cx);
    }

    fn complete_path(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.source_dialog.as_mut() else {
            return;
        };
        let Some((generation, parent)) = form.begin_completion() else {
            return;
        };
        let request = form.directory_request(&parent);
        self.fetch_listing(generation, request, cx);
        cx.notify();
    }

    fn schedule_completion(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(theme::REMOTE_COMPLETION_DEBOUNCE).await;
            if let Some(shell) = this.upgrade() {
                shell.update(cx, |shell, cx| shell.complete_path(cx));
            }
        })
        .detach();
    }

    fn fetch_listing(
        &mut self,
        generation: u64,
        request: Result<RemoteDirectoryRequest, Error>,
        cx: &mut Context<Self>,
    ) {
        let remote = self.remote_runtime().ok_or(Error::RemoteSessionUnavailable);
        let listing = match (request, remote) {
            (Ok(request), Ok(remote)) => remote.list_directory(request),
            (Err(error), _) | (_, Err(error)) => {
                self.report(copy::REMOTE_DIRECTORY_FAILED, error, cx);
                return;
            }
        };
        self.spawn_remote_job(
            copy::JOB_LISTING_DIRECTORY,
            copy::REMOTE_DIRECTORY_FAILED,
            listing,
            cx,
            move |shell, listed, cx| shell.directory_listed(generation, listed, cx),
        );
    }

    fn directory_listed(
        &mut self,
        generation: u64,
        listing: RemoteDirectoryListing,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) =
            self.source_dialog.as_mut().filter(|form| form.step() != RemoteStep::Hosts)
        {
            form.listed(generation, listing);
        }
        cx.notify();
    }

    fn list_current_directory(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.source_dialog.as_ref().map(|form| form.listing_path().to_owned()) {
            self.list_directory(path, cx);
        }
    }

    fn select_host(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.source_dialog.as_mut().is_some_and(|form| form.select_host(index)) {
            self.list_current_directory(cx);
            self.resolve_ssh_user(cx);
        }
    }

    fn resolve_ssh_user(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self
            .source_dialog
            .as_ref()
            .filter(|form| form.kind() == SourceKind::Remote && form.step() == RemoteStep::Details)
        else {
            return;
        };
        let requested = form.ssh_target();
        let Some(remote) = self.remote_runtime() else {
            return;
        };
        let target = match requested {
            Ok(target) => target,
            Err(error) => {
                self.report(copy::REMOTE_USER_FAILED, error, cx);
                return;
            }
        };
        let resolving = remote.effective_ssh_user(target.clone());
        self.spawn_remote_job(
            copy::JOB_RESOLVING_SSH_USER,
            copy::REMOTE_USER_FAILED,
            resolving,
            cx,
            move |shell, user, cx| {
                if let Some(form) = shell.source_dialog.as_mut() {
                    form.resolved_user(&target, user);
                }
                cx.notify();
            },
        );
    }

    fn source_enter(&mut self, cx: &mut Context<Self>) {
        let choosing_host = self.source_dialog.as_ref().is_some_and(|form| {
            form.kind() == SourceKind::Remote && form.step() == RemoteStep::Hosts
        });
        let awaiting_connection =
            self.source_dialog.as_ref().is_some_and(SourceForm::awaiting_connection);
        if choosing_host {
            self.select_host(0, cx);
        } else if awaiting_connection {
            self.connect_remote_from_clone(cx);
        } else {
            self.submit_source(cx);
        }
    }

    fn source_action(&mut self, action: SourceDialogAction, cx: &mut Context<Self>) {
        match action {
            SourceDialogAction::Type(field, text) => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.set_text(field, text);
                    if field == SourceField::Path && form.kind() == SourceKind::Remote {
                        self.schedule_completion(cx);
                    }
                }
            }
            SourceDialogAction::Browse => self.browse_clone_destination(cx),
            SourceDialogAction::BrowseForge => {
                self.close_source_dialog();
                self.open_forge_clone(None, cx)
            }
            SourceDialogAction::SelectDepth(depth) => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.select_depth(depth);
                }
            }
            SourceDialogAction::Submit => self.submit_source(cx),
            SourceDialogAction::Enter => self.source_enter(cx),
            SourceDialogAction::Cancel => self.close_source_dialog(),
            SourceDialogAction::SelectHost(index) => self.select_host(index, cx),
            SourceDialogAction::EnterManual => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.enter_manual();
                }
            }
            SourceDialogAction::BackToHosts => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.back_to_hosts();
                }
            }
            SourceDialogAction::SelectTarget(target) => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.select_target(target);
                }
                if target == CloneTarget::Remote {
                    self.refresh_remote_endpoint(None, cx);
                }
            }
            SourceDialogAction::ConnectRemote => self.connect_remote_from_clone(cx),
            SourceDialogAction::SelectSession(index) => {
                if let Some(form) = self.source_dialog.as_mut() {
                    form.select_session(index);
                }
            }
            SourceDialogAction::ListDirectory => self.list_current_directory(cx),
            SourceDialogAction::OpenDirectory(index) => {
                let child = self.source_dialog.as_mut().and_then(|form| form.open_directory(index));
                if let Some(child) = child {
                    self.list_directory(child, cx);
                }
            }
            SourceDialogAction::ParentDirectory => {
                let parent = self.source_dialog.as_ref().and_then(SourceForm::parent_path);
                if let Some(parent) = parent {
                    self.list_directory(parent, cx);
                }
            }
        }
        cx.notify();
    }

    fn submit_source(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.source_dialog.as_mut() else {
            return;
        };
        let submitted = match form.kind() {
            SourceKind::Clone => {
                let target = form.target();
                let endpoint = form.remote_endpoint().map(str::to_owned);
                let folder = form.text(SourceField::Destination).to_owned();
                form.clone_request()
                    .and_then(|request| match (target, endpoint) {
                        (CloneTarget::Local, _) => {
                            self.last_clone_folder = Some(folder);
                            self.dashboard.update(cx, |dashboard, cx| {
                                dashboard.clone_repository(request, cx)
                            });
                            Ok(())
                        }
                        (CloneTarget::Remote, Some(endpoint)) => {
                            self.start_remote_clone(endpoint, request, cx)
                        }
                        (CloneTarget::Remote, None) => Err(Error::RemoteSessionUnavailable),
                    })
                    .map_err(|error| (copy::CLONE_START_FAILED, error))
            }
            SourceKind::Remote => form
                .validated_remote_uri()
                .map(|uri| {
                    self.dashboard.update(cx, |dashboard, cx| dashboard.reopen_remote(uri, cx))
                })
                .map_err(|error| (copy::REMOTE_CONNECT_FAILED, error)),
        };
        match submitted {
            Ok(()) => self.source_dialog = None,
            Err((summary, error)) => self.report(summary, error, cx),
        }
    }

    fn browse_clone_destination(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(directory_options(copy::CLONE_BROWSE_PROMPT));
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let paths = picked_paths(picked, &messages, cx).await;
            if let Some(shell) = this.upgrade() {
                shell.update(cx, |shell, cx| shell.browsed(paths, cx));
            }
        })
        .detach();
    }

    fn browsed(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let (Some(parent), Some(form)) = (paths.first(), self.source_dialog.as_mut()) {
            form.browsed(parent);
        }
        cx.notify();
    }

    fn travel(&mut self, step: fn(&mut ShellHistory) -> Option<ShellPage>, cx: &mut Context<Self>) {
        if let Some(page) = step(&mut self.history) {
            self.navigation.select(page);
            self.show_page(cx);
            self.cancel_review_open_away_from(page, cx);
            self.persist_shown_page(cx);
        }
    }

    fn cancel_review_open_away_from(&self, page: ShellPage, cx: &mut Context<Self>) {
        if page != ShellPage::PullRequests
            && let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned()
        {
            panel.update(cx, |panel, _| panel.cancel_pending_review_open());
        }
    }

    fn open_path(&self) -> Option<&Path> {
        self.tabs.active().filter(|open| open.view().is_some()).and_then(OpenRepository::path)
    }

    fn sync_dashboard_refresh(&self, cx: &Context<Self>) {
        let suspended = self.navigation.page() != ShellPage::Dashboard;
        self.dashboard.read(cx).set_refresh_suspended(suspended);
    }

    fn show_page(&mut self, cx: &mut Context<Self>) {
        if self.navigation.page() != ShellPage::Settings
            && let Some(settings) = &self.settings
        {
            settings.update(cx, |settings, cx| settings.leave(cx));
        }
        self.sync_dashboard_refresh(cx);
        self.focus_settings = self.navigation.page() == ShellPage::Settings;
        self.focus_agents = self.navigation.page() == ShellPage::Agents;
        if let Some(agents) = &self.agents {
            let shown = self.focus_agents;
            agents.update(cx, |view, cx| view.set_shown(shown, cx));
        }
        cx.notify();
    }

    fn build_view(
        &mut self,
        runtime: RepositoryRuntime,
        path: PathBuf,
        display: RepositoryDisplay,
        cx: &mut Context<Self>,
    ) -> Entity<RepositoryView> {
        let jobs = self.dashboard.read(cx).jobs().clone();
        let messages = self.messages.clone();
        let drafts = Rc::clone(&self.drafts);
        let header = RepositoryHeader {
            label: SharedString::from(display.name),
            location: display.location,
            recents: self.dashboard.read(cx).every_recent(),
        };
        let watched = path.clone();
        let view =
            cx.new(|cx| RepositoryView::new(runtime, path, header, messages, jobs, drafts, cx));
        if let Some(backend) = self.backend.clone() {
            view.update(cx, |view, cx| view.attach_managed(backend, cx));
        }
        if let Some(spaces) = self.spaces.clone() {
            view.update(cx, |view, cx| view.attach_spaces(spaces, cx));
        }
        if self.store.is_some()
            && let Some(scope) = self.stored_diff_scope(cx)
        {
            view.update(cx, |view, cx| view.set_diff_scope(scope, cx));
        }
        if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
            view.update(cx, |view, cx| view.attach_saved_views(panel, cx));
        }
        cx.subscribe(&view, move |this, view, event: &RepositoryEvent, cx| match event {
            RepositoryEvent::Closed => this.close_view(view.entity_id(), cx),
            RepositoryEvent::Open(path) => this.open_repository(path.clone(), cx),
            RepositoryEvent::OpenSubmodule(path) => {
                let parent = view.read(cx).parent_identity();
                this.open_repository(path.clone(), cx);
                this.link_parent(path, parent, cx);
            }
            RepositoryEvent::OpenRecent(path) => {
                let path = path.clone();
                this.dashboard.update(cx, |dashboard, cx| dashboard.open_recent(path, cx))
            }
            RepositoryEvent::AccountsChanged => {
                this.provider_accounts_changed(cx);
                this.reload_settings_accounts(cx);
            }
            RepositoryEvent::OpenReview(target) => this.open_review(target.clone(), cx),
            RepositoryEvent::OpenAgentRun(run) => this.open_agent_run(&watched, *run, cx),
            RepositoryEvent::RunAgentOnWorktree(base) => {
                this.prepare_worktree_run(base.clone(), cx)
            }
            RepositoryEvent::OpenSavedPullRequestView(id) => this
                .update_pull_requests(cx, |panel, cx| {
                    panel.saved_action(SavedAction::Apply(SavedKind::View, id.clone()), cx)
                }),
            RepositoryEvent::OpenDependencySettings => {
                this.open_settings(SettingsDestination::Category(SettingCategory::Dependencies), cx)
            }
            RepositoryEvent::OpenAccountSettings => {
                this.open_settings(SettingsDestination::Managed(ManagedPage::GitAccounts), cx)
            }
            RepositoryEvent::PrepareAgentFlow(draft) => this.prepare_agent_flow(draft.clone(), cx),
            RepositoryEvent::PickRepository => {
                this.dashboard.update(cx, |dashboard, cx| dashboard.pick_and_open(cx))
            }
            RepositoryEvent::RemoveRecent(path) => this.remove_unavailable(PathBuf::from(path), cx),
            RepositoryEvent::WorkingTreeChanged => {
                this.dashboard.read(cx).refresh_path(watched.display().to_string())
            }
        })
        .detach();
        view
    }

    fn link_parent(
        &mut self,
        path: &Path,
        parent: (PathBuf, SharedString),
        cx: &mut Context<Self>,
    ) {
        let child = self.tabs.entry_for_path(path).and_then(OpenRepository::view).cloned();
        if let Some(child) = child {
            child.update(cx, |child, _| child.set_parent(parent));
        }
    }

    fn report_remote_recent(&mut self, group: String, detail: String, cx: &mut Context<Self>) {
        let key = MessageKey::bare(group, MessageKind::RemoteRecentMalformed);
        self.messages.update(cx, |messages, cx| {
            messages.push_keyed(key, copy::REMOTE_RECENT_READ_FAILED, Some(detail), cx)
        });
    }

    fn report_reopen_failed(&mut self, uri: String, detail: String, cx: &mut Context<Self>) {
        let key = MessageKey::bare(uri, MessageKind::RepositoryUnavailable);
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_key(&key, cx);
            messages.push_keyed(key, copy::REOPEN_FAILED, Some(detail), cx)
        });
    }

    fn reopen_tab(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !is_remote_path(&path) {
            return self.open_repository(path, cx);
        }
        let uri = match self.tabs.entry_for_path(&path).and_then(|open| open.reconnect.clone()) {
            Some(reconnect) => reconnect,
            None => path.display().to_string(),
        };
        match remote_recent_target(&uri) {
            Ok(RemoteRecentTarget::Reconnectable(_)) => {
                self.dashboard.update(cx, |dashboard, cx| dashboard.reopen_remote(uri, cx))
            }
            Ok(RemoteRecentTarget::Session) => {
                self.report_reopen_failed(uri, copy::REOPEN_NO_RECONNECT.to_owned(), cx)
            }
            Err(error) => self.report_reopen_failed(uri, error.to_string(), cx),
        }
    }

    fn open_remote_repository(
        &mut self,
        endpoint: PathBuf,
        reconnect: String,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.repository_runtime.clone() else {
            return;
        };
        let name = match repository_display(&endpoint, runtime.remote().map(|remote| &**remote)) {
            Ok(display) => display.name,
            Err(error) => return self.report(copy::OPEN_FAILED, error, cx),
        };
        let stale = |open: &OpenRepository| {
            matches!(
                &open.body,
                TabBody::Repository { path, content: TabContent::Unavailable(..) }
                    if path
                        .to_str()
                        .map(remote_recent_target)
                        .is_some_and(|target| matches!(target, Ok(RemoteRecentTarget::Session)))
            ) && *open.label == *name
        };
        let replaced = self.tabs.tabs().iter().position(|open| {
            open.reconnect.as_deref() == Some(reconnect.as_str())
                || open.path().and_then(Path::to_str) == Some(reconnect.as_str())
                || stale(open)
        });
        let occupied = self.tabs.index_of_path(&endpoint).is_some();
        if let Some(index) = replaced.filter(|_| !occupied) {
            self.retire_tab_messages(index, cx);
            if let Some(open) = self.tabs.get_mut(index) {
                open.body =
                    TabBody::Repository { path: endpoint.clone(), content: TabContent::Deferred };
            }
        }
        self.open_repository(endpoint.clone(), cx);
        if let Some(open) =
            self.tabs.iter_mut().find(|open| open.path() == Some(endpoint.as_path()))
        {
            open.reconnect = Some(reconnect);
        }
    }

    fn open_repository(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(runtime) = self.repository_runtime.clone() else {
            return;
        };
        let display = match repository_display(&path, runtime.remote().map(|remote| &**remote)) {
            Ok(display) => display,
            Err(error) => return self.report(copy::OPEN_FAILED, error, cx),
        };
        let label = SharedString::from(display.name.clone());
        self.navigation.reveal(ShellPage::Workspace);
        self.sync_dashboard_refresh(cx);
        self.history.record(ShellPage::Workspace);
        let existing = self.tabs.index_of_path(&path);
        let already_open = existing
            .and_then(|index| self.tabs.get(index))
            .is_some_and(|open| open.view().is_some());
        if !already_open {
            if let Some(index) = existing {
                self.retire_tab_messages(index, cx);
            }
            let view = self.build_view(runtime, path.clone(), display, cx);
            let body = TabBody::Repository { path, content: TabContent::Open(view) };
            match existing.and_then(|index| self.tabs.get_mut(index)) {
                Some(slot) => {
                    slot.body = body;
                    slot.label = label;
                }
                None => {
                    if let Err(error) = self.push_tab(body, label) {
                        return self.report(copy::OPEN_FAILED, error, cx);
                    }
                }
            }
        }
        if let Some(index) = existing {
            self.tabs.activate(index);
            if already_open && let Some(view) = self.tabs.get(index).and_then(OpenRepository::view)
            {
                view.update(cx, |view, cx| view.reload(cx));
            }
        }
        self.foreign_active = None;
        self.tab_changed(cx);
    }

    fn retire_tab_messages(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(view) = self.tabs.get(index).and_then(OpenRepository::view) {
            view.update(cx, |view, cx| view.retire_worktree_messages(cx));
        }
    }

    pub fn watch_profile_writer(&self, cx: &mut Context<Self>) {
        self.footer.update(cx, |footer, cx| footer.watch_profile_writer(cx));
    }

    fn repository_shortcut(&mut self, shortcut: RepositoryShortcut, cx: &mut Context<Self>) {
        if self.navigation.page() != ShellPage::Workspace {
            return;
        }
        if let Some(view) = self.repository_view() {
            view.update(cx, |view, cx| view.shortcut(shortcut, cx));
        }
    }

    fn focus_page_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.navigation.page() {
            ShellPage::Dashboard => {
                self.dashboard.update(cx, |dashboard, cx| dashboard.focus_search(window, cx))
            }
            ShellPage::PullRequests => {
                if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
                    panel.update(cx, |panel, cx| panel.focus_search(window, cx));
                }
            }
            ShellPage::Workspace => self.repository_shortcut(RepositoryShortcut::FocusSearch, cx),
            ShellPage::Agents => {
                if let Some(agents) = self.agents.clone() {
                    agents.update(cx, |agents, cx| agents.focus_search(window, cx));
                }
            }
            ShellPage::Settings => {
                if let Some(settings) = self.settings.clone() {
                    settings.update(cx, |settings, cx| settings.focus_search(window, cx));
                }
            }
        }
    }

    fn shortcut_listener<A: 'static>(
        shortcut: RepositoryShortcut,
        cx: &mut Context<Self>,
    ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &A, _, cx| this.repository_shortcut(shortcut, cx))
    }

    fn review_or(
        &mut self,
        action: ReviewAction,
        cx: &mut Context<Self>,
        otherwise: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        match self.shown_review().cloned() {
            Some(view) if view.read(cx).accepts(&action) => {
                view.update(cx, |view, cx| view.handle(action, cx))
            }
            _ => otherwise(self, cx),
        }
    }

    fn review_listener<A: 'static>(
        action: ReviewAction,
        cx: &mut Context<Self>,
    ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &A, _, cx| {
            this.review_or(action.clone(), cx, |_, cx| cx.propagate())
        })
    }

    fn merge_listener<A: 'static>(
        review: ReviewAction,
        kind: MergeShortcutKind,
        cx: &mut Context<Self>,
    ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &A, _, cx| match (this.shown_review(), this.navigation.page()) {
            (Some(_), _) => this.review_or(review.clone(), cx, |_, cx| cx.propagate()),
            (None, ShellPage::Workspace) => {
                this.repository_shortcut(RepositoryShortcut::PullRequestMerge(kind), cx)
            }
            (None, ShellPage::PullRequests) => {
                if let Some(panel) = this.dashboard.read(cx).pull_request_panel().cloned() {
                    panel.update(cx, |panel, cx| panel.merge_shortcut(kind, cx));
                }
            }
            _ => cx.propagate(),
        })
    }

    fn review_or_repository_listener<A: 'static>(
        review: ReviewAction,
        shortcut: RepositoryShortcut,
        cx: &mut Context<Self>,
    ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &A, _, cx| match this.shown_review() {
            Some(_) => this.review_or(review.clone(), cx, |_, cx| cx.propagate()),
            None => this.repository_shortcut(shortcut, cx),
        })
    }

    fn zoom_listener<A: 'static>(
        review: ReviewAction,
        zoom: InterfaceZoom,
        cx: &mut Context<Self>,
    ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &A, _, cx| {
            this.review_or(review.clone(), cx, |this, cx| this.zoom(zoom, cx))
        })
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette.clear();
        if self.palette_input.is_none() {
            self.close_chrome_menus();
            if self.footer.read(cx).shortcuts_open() {
                self.footer.update(cx, |footer, cx| footer.toggle_shortcuts(window, cx));
            }
            self.palette_return_focus = window.focused(cx);
            let input =
                SearchInput::new(copy::PALETTE_PLACEHOLDER, window, cx, |shell, query, _, cx| {
                    shell.palette.set_query(query);
                    shell.reveal_palette_selection(cx);
                    cx.notify();
                });
            input.focus(window, cx);
            self.palette_input = Some(input);
            self.reveal_palette_selection(cx);
        } else {
            self.palette_input = None;
            match self.palette_return_focus.take() {
                Some(previous) => window.focus(&previous, cx),
                None => window.blur(cx),
            }
        }
        cx.notify();
    }

    pub fn palette_entries(&self, cx: &App) -> Vec<PaletteEntry> {
        let dashboard = self.dashboard.read(cx);
        let pull_requests: Vec<_> = dashboard
            .pull_request_panel()
            .into_iter()
            .flat_map(|panel| panel.read(cx).rows())
            .collect();
        let refs: Vec<_> =
            self.repository_view().iter().flat_map(|view| view.read(cx).palette_refs()).collect();
        palette_entries(
            &PaletteSources {
                registry: cx.global::<ShortcutRegistry>(),
                repositories: &dashboard.model().rows,
                refs: &refs,
                pull_requests: &pull_requests,
                repository_open: self.repository_view().is_some(),
            },
            self.palette.query(),
        )
    }

    fn run_target(&mut self, target: PaletteTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_palette(window, cx);
        match target {
            PaletteTarget::Command(id) => self.run_command(id, window, cx),
            PaletteTarget::Action(action) => self.run_action(action, cx),
            PaletteTarget::Repository(path) => {
                self.dashboard.update(cx, |dashboard, cx| dashboard.open_path(path, cx))
            }
            PaletteTarget::Ref(id) => {
                if let Some(view) = self.repository_view() {
                    view.update(cx, |view, cx| view.select(&id, cx));
                    self.select_page(ShellPage::Workspace, cx);
                }
            }
            PaletteTarget::PullRequest(row) => {
                if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
                    panel.update(cx, |panel, cx| panel.open_row(&row, cx));
                }
            }
        }
    }

    fn run_action(&mut self, action: PaletteAction, cx: &mut Context<Self>) {
        match action {
            PaletteAction::Settings => self.open_settings(SettingsDestination::Global, cx),
            PaletteAction::RepositorySettings => {
                self.open_settings(SettingsDestination::Repository, cx)
            }
            PaletteAction::Dashboard => self.select_page(ShellPage::Dashboard, cx),
            PaletteAction::Repository => self.select_page(ShellPage::Workspace, cx),
            PaletteAction::BranchForm => {
                if let Some(view) = self.repository_view() {
                    view.update(cx, |view, cx| view.open_branch_form(cx));
                    self.select_page(ShellPage::Workspace, cx);
                }
            }
            PaletteAction::LaunchWorker => {
                if let Some(view) = self.repository_view() {
                    view.update(cx, |view, cx| view.open_workers(cx));
                    self.select_page(ShellPage::Workspace, cx);
                }
            }
            PaletteAction::CodeSearch => {
                if let Some(view) = self.repository_view() {
                    view.update(cx, |view, cx| view.open_code_search(cx));
                    self.select_page(ShellPage::Workspace, cx);
                }
            }
            PaletteAction::Agents(mode) => {
                if let Some(agents) = self.agents.clone() {
                    agents.update(cx, |agents, cx| agents.open_mode(mode, cx));
                }
                self.select_page(ShellPage::Agents, cx);
            }
            PaletteAction::Surface(surface) => {
                if let Some(view) = self.repository_view() {
                    view.update(cx, |view, cx| view.open_surface(surface, cx));
                    self.select_page(ShellPage::Workspace, cx);
                }
            }
        }
    }

    fn run_command(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let action = cx
            .global::<ShortcutRegistry>()
            .commands("")
            .into_iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.action());
        match action {
            Some(action) => window.dispatch_action(action, cx),
            None => {
                let error = Error::Validation { reason: id.to_owned() };
                self.report(copy::COMMAND_NOT_FOUND, error, cx);
            }
        }
    }

    fn step_palette(&mut self, step: PaletteStep, cx: &mut Context<Self>) {
        let count = self.palette_entries(cx).len();
        self.palette.step(step, count);
        self.reveal_palette_selection(cx);
        cx.notify();
    }

    fn reveal_palette_selection(&self, cx: &App) {
        let entries = self.palette_entries(cx);
        let child = self
            .palette
            .active(entries.len())
            .and_then(|active| palette_child_index(&entries, active));
        if let Some(child) = child {
            self.palette_scroll.scroll_to_item(child);
        }
    }

    fn palette_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.palette_entries(cx);
        match event.keystroke.key.as_str() {
            KEY_ESCAPE => self.toggle_palette(window, cx),
            KEY_ENTER => {
                if let Some(entry) = self
                    .palette
                    .active(entries.len())
                    .and_then(|index| entries.get(index))
                    .filter(|entry| entry.disabled_reason.is_none())
                {
                    self.run_target(entry.target.clone(), window, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn toggle_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_input.is_some() && !self.footer.read(cx).shortcuts_open() {
            self.toggle_palette(window, cx);
        }
        self.footer.update(cx, |footer, cx| footer.toggle_shortcuts(window, cx));
    }

    pub fn open_markdown_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let active = self.tabs.active_index();
        let resolved = active
            .into_iter()
            .chain((0..self.tabs.len()).filter(|index| Some(*index) != active))
            .find_map(|index| {
                let view = self.tabs.get(index)?.view()?;
                let target = view.read(cx).markdown_link_target(url)?;
                Some((index, view.clone(), target))
            });
        match resolved {
            Some((index, view, target)) => {
                view.update(cx, |view, cx| {
                    let click = crate::molecules::IssueClick::OpenCard(target);
                    view.open_issue("", click, Default::default(), cx)
                });
                self.select_tab(index, cx);
            }
            None => super::open_external(
                Ok(Some(url.to_owned())),
                copy::MARKDOWN_LINK_OPEN_FAILED,
                &self.messages,
                None,
                cx,
            ),
        }
    }

    fn shown_repository_view(&self) -> Option<&Entity<RepositoryView>> {
        self.repository_view().filter(|_| self.navigation.page() == ShellPage::Workspace)
    }

    fn shown_review(&self) -> Option<&Entity<ReviewView>> {
        self.tabs
            .active()
            .and_then(OpenRepository::review)
            .filter(|_| self.navigation.page() == ShellPage::Workspace)
    }

    fn recovery_body(
        &self,
        label: &SharedString,
        path: &Path,
        content: &TabContent,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (unavailable, failure) = match content {
            TabContent::Unavailable(reason, failure) => (*reason, failure.clone()),
            _ => (None, None),
        };
        let shell = cx.entity();
        let reopen = (shell.clone(), path.to_path_buf());
        let remove = (shell.clone(), path.to_path_buf());
        let title =
            if is_remote_path(path) { label.to_string() } else { copy::home_relative(path) };
        repository_recovery(
            title,
            None,
            !is_remote_path(path),
            Some(RecoveryNotice {
                line: copy::TAB_UNAVAILABLE_BODY,
                detail: failure
                    .or_else(|| unavailable.map(|reason| unavailable_line(reason).into())),
            }),
            TAB_UNAVAILABLE_BODY_ID,
            RecoveryHandlers {
                reopen: Box::new(move |_, _, cx| {
                    let path = reopen.1.clone();
                    reopen.0.update(cx, |shell, cx| shell.reopen_tab(path, cx))
                }),
                locate: Box::new(move |_, _, cx| {
                    shell.update(cx, |shell, cx| {
                        shell.dashboard.update(cx, |dashboard, cx| dashboard.pick_and_open(cx))
                    })
                }),
                remove: Box::new(move |_, _, cx| {
                    let path = remove.1.clone();
                    remove.0.update(cx, |shell, cx| shell.remove_unavailable(path, cx))
                }),
            },
        )
        .into_any_element()
    }

    pub fn repository_view(&self) -> Option<&Entity<RepositoryView>> {
        self.tabs.active().and_then(OpenRepository::view)
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme::palette();
        self.observe_window(window, cx);
        window.set_rem_size(px(palette.rem_size_px));
        if window.focused(cx).is_none() {
            window.focus(&self.root_focus, cx);
        }
        self.sync_footer_review(cx);
        let content: AnyElement =
            match (&self.navigation.page(), &self.settings, &self.agents, self.tabs.active()) {
                (ShellPage::Settings, Some(settings), _, _) => settings.clone().into_any_element(),
                (ShellPage::Agents, _, Some(agents), _) => agents.clone().into_any_element(),
                (ShellPage::PullRequests, _, _, _) => {
                    match self.dashboard.read(cx).pull_request_panel() {
                        Some(panel) => div()
                            .size_full()
                            .child(panel.clone().cached(StyleRefinement::default().size_full()))
                            .child(panel.read(cx).presence_layer())
                            .into_any_element(),
                        None => self.dashboard.clone().into_any_element(),
                    }
                }
                (ShellPage::Workspace, _, _, Some(open)) => match &open.body {
                    TabBody::Review { view, .. } => view.clone().into_any_element(),
                    TabBody::Repository { content: TabContent::Open(view), .. } => {
                        view.clone().into_any_element()
                    }
                    TabBody::Repository { content: TabContent::Restoring, .. } => div()
                        .size_full()
                        .debug_selector(|| TAB_RESTORING_BODY_ID.to_owned())
                        .into_any_element(),
                    TabBody::Repository { path, content } => {
                        self.recovery_body(&open.label, path, content, cx)
                    }
                },
                _ => self.dashboard.clone().into_any_element(),
            };
        if self.focus_source && (self.source_dialog.is_some() || self.forge_clone.is_some()) {
            window.focus(&self.source_focus, cx);
        }
        self.focus_source = false;
        if self.focus_settings
            && let Some(settings) = &self.settings
        {
            settings.update(cx, |view, cx| view.focus(window, cx));
            self.focus_settings = false;
        }
        if self.focus_agents
            && let Some(agents) = &self.agents
        {
            agents.update(cx, |view, cx| view.focus(window, cx));
            self.focus_agents = false;
        }
        let shell = cx.entity();
        let on_page: ActionHandler<ShellPage> =
            Rc::new(move |page, cx| shell.update(cx, |shell, cx| shell.select_page(page, cx)));
        let on_chrome: ActionHandler<ChromeAction> = {
            let shell = cx.entity();
            Rc::new(move |action, cx| shell.update(cx, |shell, cx| shell.chrome_action(action, cx)))
        };
        let remote = self.repository_runtime.as_ref().and_then(RepositoryRuntime::remote).cloned();
        let on_window: WindowControlHandler =
            Rc::new(|action, window, _| perform_window_control(action, window));
        if let Some(drag) = self.tab_drag.as_mut().filter(|drag| drag.is_active()) {
            let (pointer_x, pointer_y) = self.tab_pointer;
            let scrolled = self.tab_scroll.scroll_toward_edge(pointer_x);
            drag.pointer_moved(pointer_x - self.tab_scroll.offset_x(), pointer_y);
            if scrolled {
                window.request_animation_frame();
            }
        }
        let on_press: TabPressHandler = {
            let shell = cx.entity();
            Rc::new(move |index: usize, event: &MouseDownEvent, _: &mut Window, cx: &mut App| {
                shell.update(cx, |shell, _| shell.begin_tab_drag(index, event))
            })
        };
        let repositories: Vec<RepositoryTab> = self
            .tabs
            .tabs()
            .iter()
            .enumerate()
            .map(|(index, open)| RepositoryTab {
                label: open.label.clone(),
                status: tab_status(open, remote.as_deref(), &self.remote_health, |_, _| {}),
                offset_px: match &self.tab_drag {
                    Some(drag) => drag.displacement_for(&index),
                    None => 0.0,
                },
                agents: match &self.tab_agents {
                    Some((path, running)) if open.path() == Some(path.as_path()) => *running,
                    _ => 0,
                },
            })
            .collect();
        let account_lines: Vec<(ProviderKind, String)> = match self.account_menu_open {
            true => self
                .dashboard
                .read(cx)
                .pull_request_panel()
                .map(|panel| panel.read(cx).account_lines())
                .into_iter()
                .flatten()
                .collect(),
            false => Vec::new(),
        };
        let covered_width_px = self
            .shown_repository_view()
            .map_or(0.0, |repository| repository.read(cx).right_controls_width_px());
        let footer = self.footer.read(cx);
        let modal = footer.shortcuts_filter().cloned().map(|filter| {
            let footer_entity = self.footer.clone();
            deferred(
                div()
                    .absolute()
                    .size_full()
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .key_context(TEXT_FIELD_CONTEXT)
                    .track_focus(footer.shortcuts_focus())
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        this.footer.update(cx, |footer, cx| footer.shortcuts_key(event, window, cx))
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.footer
                                .update(cx, |footer, cx| footer.toggle_shortcuts(window, cx));
                            window.prevent_default();
                        }),
                    )
                    .child(
                        div()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(shortcuts_modal(
                                cx.global::<ShortcutRegistry>(),
                                footer.shortcuts_query(),
                                &filter,
                                window.viewport_size().height * theme::OVERLAY_MAX_HEIGHT_FRACTION,
                                move |_: &ClickEvent, window, cx| {
                                    footer_entity.update(cx, |footer, cx| {
                                        footer.toggle_shortcuts(window, cx)
                                    })
                                },
                            )),
                    ),
            )
        });
        let palette_overlay = self.palette_input.as_ref().map(|input| {
            let shell = cx.entity();
            let entries = self.palette_entries(cx);
            let on_pick: PickHandler = Rc::new(move |target, window, cx| {
                shell.update(cx, |shell, cx| shell.run_target(target, window, cx))
            });
            deferred(
                dismissable_overlay(
                    command_palette(
                        &entries,
                        &self.palette,
                        input.state(),
                        window.viewport_size().height * theme::OVERLAY_MAX_HEIGHT_FRACTION,
                        &self.palette_scroll,
                        &on_pick,
                    ),
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        this.toggle_palette(window, cx)
                    }),
                )
                .key_context(TEXT_FIELD_TAB_OWNER_CONTEXT)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    this.palette_key(event, window, cx)
                }))
                .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                    this.step_palette(PaletteStep::Previous, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                    this.step_palette(PaletteStep::Next, cx);
                    cx.stop_propagation();
                })),
            )
        });
        let source_overlay = self.source_dialog.as_ref().map(|form| {
            let shell = cx.entity();
            let on_source: ActionHandler<SourceDialogAction> = Rc::new(move |action, cx| {
                shell.update(cx, |shell, cx| shell.source_action(action, cx))
            });
            deferred(
                dismissable_overlay(
                    source_dialog(form, &on_source, &self.clone_target_focus, cx),
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.source_action(SourceDialogAction::Cancel, cx)
                    }),
                )
                .trap_focus(&self.source_focus)
                .on_escape(cx.listener(|this, _: &KeyDownEvent, _, cx| {
                    this.close_source_dialog();
                    cx.notify();
                })),
            )
        });
        let forge_overlay = self.forge_clone.as_ref().map(|forge| {
            deferred(
                dismissable_overlay(
                    forge.clone(),
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.forge_clone = None;
                        cx.notify();
                    }),
                )
                .trap_focus(&self.source_focus)
                .on_escape(cx.listener(|this, _: &KeyDownEvent, _, cx| {
                    this.forge_clone = None;
                    cx.notify();
                })),
            )
        });
        div()
            .relative()
            .key_context(APP_SHELL_CONTEXT)
            .track_focus(&self.root_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_ESCAPE {
                    this.cancel_tab_drag(cx);
                    this.review_or(ReviewAction::SetVerdictMenu(false), cx, |_, _| {});
                    if this.close_chrome_menus() {
                        cx.notify();
                    }
                }
            }))
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    this.tab_pointer_moved(event, cx)
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.tab_drag_finished(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.tab_drag_finished(cx)),
            )
            .on_action(cx.listener(|this, action: &crate::atoms::OpenMarkdownLink, _, cx| {
                this.open_markdown_link(&action.0, cx)
            }))
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrev, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
                this.toggle_palette(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &OpenShortcuts, window, cx| {
                    this.toggle_shortcuts(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &RefreshRepositories, _, cx| {
                this.dashboard.update(cx, |dashboard, _| dashboard.user_refresh())
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.review_or(ReviewAction::OpenCheckLogFind, cx, |this, cx| {
                    this.focus_page_search(window, cx)
                })
            }))
            .on_action(Self::shortcut_listener::<ToggleBlame>(RepositoryShortcut::ToggleBlame, cx))
            .on_action(Self::shortcut_listener::<FetchRepository>(
                RepositoryShortcut::Run(CommandKind::Fetch),
                cx,
            ))
            .on_action(Self::shortcut_listener::<PullRepository>(
                RepositoryShortcut::Run(CommandKind::Pull),
                cx,
            ))
            .on_action(Self::shortcut_listener::<PushRepository>(
                RepositoryShortcut::Run(CommandKind::Push),
                cx,
            ))
            .on_action(Self::shortcut_listener::<CommitStaged>(RepositoryShortcut::Commit, cx))
            .on_action(Self::shortcut_listener::<StageSelected>(RepositoryShortcut::Stage, cx))
            .on_action(Self::shortcut_listener::<UnstageSelected>(RepositoryShortcut::Unstage, cx))
            .on_action(Self::shortcut_listener::<MoveCommitUp>(
                RepositoryShortcut::MoveCommit(CommitMoveDirection::Newer),
                cx,
            ))
            .on_action(Self::shortcut_listener::<MoveCommitDown>(
                RepositoryShortcut::MoveCommit(CommitMoveDirection::Older),
                cx,
            ))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.run_action(PaletteAction::Settings, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowRepository, _, cx| {
                this.run_action(PaletteAction::Repository, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowPullRequests, _, cx| {
                this.select_page(ShellPage::PullRequests, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ShowAgents, _, cx| this.select_page(ShellPage::Agents, cx)),
            )
            .on_action(Self::review_listener::<ReviewNextFile>(ReviewAction::NextFile, cx))
            .on_action(Self::review_listener::<ReviewPreviousFile>(ReviewAction::PreviousFile, cx))
            .on_action(Self::review_listener::<ReviewNextPullRequest>(
                ReviewAction::ListNeighbour(1),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewPreviousPullRequest>(
                ReviewAction::ListNeighbour(-1),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewToggleTree>(ReviewAction::ToggleTree, cx))
            .on_action(Self::review_listener::<ReviewShowFiles>(
                ReviewAction::SetMode(ReviewMode::Files),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewShowConstellation>(
                ReviewAction::SetMode(ReviewMode::Constellation),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewNextStack>(
                ReviewAction::StackNeighbour(-1),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewPreviousStack>(
                ReviewAction::StackNeighbour(1),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewToggleNode>(ReviewAction::ToggleNode, cx))
            .on_action(Self::review_listener::<ReviewFit>(ReviewAction::Fit, cx))
            .on_action(Self::review_listener::<ReviewMarkRead>(ReviewAction::MarkRead, cx))
            .on_action(Self::review_listener::<ReviewApprove>(
                ReviewAction::OpenSubmit(ReviewVerdict::Approve),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewRequestChanges>(
                ReviewAction::OpenSubmit(ReviewVerdict::RequestChanges),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewComment>(
                ReviewAction::OpenConversationComment,
                cx,
            ))
            .on_action(Self::review_listener::<ReviewSubmit>(
                ReviewAction::SetVerdictMenu(true),
                cx,
            ))
            .on_action(Self::merge_listener::<ReviewMerge>(
                ReviewAction::Merge,
                MergeShortcutKind::Merge,
                cx,
            ))
            .on_action(Self::merge_listener::<ReviewAutoMerge>(
                ReviewAction::AutoMerge,
                MergeShortcutKind::AutoMerge,
                cx,
            ))
            .on_action(Self::review_listener::<ReviewNextCheckError>(
                ReviewAction::NextCheckLogError,
                cx,
            ))
            .on_action(Self::review_listener::<ReviewPreviousCheckError>(
                ReviewAction::PreviousCheckLogError,
                cx,
            ))
            .on_action(Self::review_listener::<ReviewToggleCheckWrap>(
                ReviewAction::ToggleCheckLogWrap,
                cx,
            ))
            .on_action(Self::review_listener::<ReviewNextThread>(
                ReviewAction::StepThread { forward: true },
                cx,
            ))
            .on_action(Self::review_listener::<ReviewPreviousThread>(
                ReviewAction::StepThread { forward: false },
                cx,
            ))
            .on_action(cx.listener(|this, _: &ReviewShortcutHelp, window, cx| {
                match this.shown_review() {
                    Some(_) => this.toggle_shortcuts(window, cx),
                    None => cx.propagate(),
                }
            }))
            .on_action(Self::review_or_repository_listener::<DiffPreviousHunk>(
                ReviewAction::DiffHunk { forward: false },
                RepositoryShortcut::DiffHunk { forward: false },
                cx,
            ))
            .on_action(Self::review_or_repository_listener::<DiffNextHunk>(
                ReviewAction::DiffHunk { forward: true },
                RepositoryShortcut::DiffHunk { forward: true },
                cx,
            ))
            .on_action(cx.listener(|this, _: &NewTab, _, cx| this.open_repository_picker(cx)))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| this.close_active_tab(cx)))
            .on_action(cx.listener(|this, _: &quit::QuitApplication, _, cx| this.quit_or_ask(cx)))
            .on_action(cx.listener(|this, _: &MoveTabLeft, _, cx| this.move_active_tab(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveTabRight, _, cx| this.move_active_tab(1, cx)))
            .on_action(Self::zoom_listener::<ZoomIn>(ReviewAction::Zoom(1), InterfaceZoom::In, cx))
            .on_action(Self::zoom_listener::<ZoomOut>(
                ReviewAction::Zoom(-1),
                InterfaceZoom::Out,
                cx,
            ))
            .on_action(Self::zoom_listener::<ZoomReset>(
                ReviewAction::Fit,
                InterfaceZoom::Reset,
                cx,
            ))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme::palette().background))
            .text_color(rgb(theme::palette().text))
            .text_size(px(palette.font_size_px))
            .child(tab_strip(
                TabStrip {
                    active_tab: self
                        .tabs
                        .active_index()
                        .filter(|_| self.navigation.page() == ShellPage::Workspace),
                    repositories,
                    scroll: Rc::clone(&self.tab_scroll),
                    maximized: window.is_maximized(),
                    decorations: window.window_decorations(),
                    can_go_back: self.history.can_go_back(),
                    can_go_forward: self.history.can_go_forward(),
                    tab_menu_open: self.tab_menu_open,
                    source_menu_open: self.source_menu_open,
                    opening: self.repository_opening(cx),
                    search_hint: cx
                        .global::<ShortcutRegistry>()
                        .chord_label(OPEN_COMMAND_PALETTE_ID),
                },
                &on_chrome,
                &on_window,
                &on_press,
            ))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(icon_rail(
                        self.navigation.page(),
                        !self.tabs.is_empty(),
                        self.account_menu_open,
                        &account_lines,
                        &on_page,
                        &on_chrome,
                    ))
                    .child(
                        div()
                            .debug_selector(|| SHELL_STAGE_SELECTOR.to_owned())
                            .flex_1()
                            .min_w_0()
                            .p(px(theme::ISLAND_GAP_PX))
                            .child(content),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(theme::TOAST_BOTTOM_OFFSET_PX))
                    .right(px(theme::TOAST_RIGHT_OFFSET_PX + covered_width_px))
                    .child(self.messages.clone()),
            )
            .child(self.footer.clone())
            .children(modal)
            .children(self.dashboard.read(cx).consent())
            .children(palette_overlay)
            .children(source_overlay)
            .children(forge_overlay)
            .children(self.spaces.clone())
            .child(self.feedback.clone())
            .children(window_resize_edges(window))
    }
}

#[cfg(feature = "qa-bridge")]
impl AppShell {
    pub fn qa_snapshot(&self, window_focused: bool) -> crate::qa_bridge::protocol::Snapshot {
        use crate::qa_bridge::protocol::{Modal, Snapshot};
        let modal = [
            (self.palette_input.is_some(), Modal::CommandPalette),
            (self.source_dialog.is_some(), Modal::SourceDialog),
            (self.account_menu_open, Modal::AccountMenu),
            (self.tab_menu_open, Modal::TabMenu),
            (self.source_menu_open, Modal::SourceMenu),
        ]
        .into_iter()
        .find_map(|(open, modal)| open.then_some(modal));
        Snapshot {
            page: self.navigation.page().into(),
            active_tab: self.tabs.active_index(),
            tabs: self
                .tabs
                .tabs()
                .iter()
                .map(|tab| tab.path().map(|path| path.display().to_string()))
                .collect(),
            repository_path: self.shown_repository().map(|(_, path)| path.display().to_string()),
            modal,
            window_focused,
        }
    }

    pub fn qa_select_tab(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        let known = index < self.tabs.len();
        if known {
            self.select_tab(index, cx);
        }
        known
    }

    pub fn qa_report(&self, error: Error, cx: &mut Context<Self>) {
        self.report(crate::qa_bridge::BRIDGE_UNAVAILABLE, error, cx);
    }

    pub fn qa_open_page(&mut self, page: ShellPage, cx: &mut Context<Self>) {
        self.select_page(page, cx);
    }
}

fn provider_state_notice(state: ProviderState) -> Option<&'static str> {
    match state {
        ProviderState::Ok => None,
        ProviderState::RateLimited => Some(copy::REVIEW_SYNC_RATE_LIMITED),
        ProviderState::Offline => Some(copy::REVIEW_SYNC_OFFLINE),
    }
}

fn saas_state_notice(state: SaasState) -> Option<&'static str> {
    match state {
        SaasState::Ok | SaasState::SignedOut => None,
        SaasState::Down => Some(copy::REVIEW_SYNC_SAAS_DOWN),
        SaasState::Refused => Some(copy::REVIEW_SYNC_SAAS_REFUSED),
    }
}

#[derive(Default)]
struct SyncBatch {
    faults: Vec<String>,
    item_failures: Vec<(String, Arc<Error>)>,
    states: Vec<&'static str>,
    missed: u64,
}

impl SyncBatch {
    fn push(&mut self, event: SyncEvent) {
        match event {
            SyncEvent::Fault { reason } => self.faults.push(reason),
            SyncEvent::ListItemFailed { key, error } => {
                self.item_failures.push((copy::review_list_item_name(key.number), error))
            }
            SyncEvent::ProviderState(state) => self.states.extend(provider_state_notice(state)),
            SyncEvent::SaasState(state) => self.states.extend(saas_state_notice(state)),
            _ => {}
        }
    }
}

fn announce_sync_batch(messages: &Entity<MessageCentre>, batch: SyncBatch, cx: &mut AsyncApp) {
    let SyncBatch { faults, item_failures, states, missed } = batch;
    messages.update(cx, |messages, cx| {
        if missed > 0 {
            messages.push_warning(copy::review_sync_notices_missed(missed), cx);
        }
        for reason in faults {
            let error = Error::Validation { reason };
            messages.push_error(copy::REVIEW_SYNC_FAULT, &error, cx);
        }
        let failures: Vec<(&str, &Error)> =
            item_failures.iter().map(|(name, error)| (name.as_str(), &**error)).collect();
        messages.push_batch_errors(copy::REVIEW_LIST_SYNC_FAILED, &failures, cx);
    });
    for notice in states {
        messages.update(cx, |messages, cx| messages.push_warning(notice, cx));
    }
}
