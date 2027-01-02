mod rendering;
mod source_dialog;
mod tabs;
mod terminal;
mod trust;

mod account_watch;
mod commit_identity;
mod lfs_questions;
mod notifications;
mod palette;

use crate::messages::{
    KEYCHAIN_GROUP, MessageCentre, MessageKey, MessageKind, MessageSeverity, ToastAction,
    deliver_from_task, push_failure, push_note,
};
use crate::views::withdraw_install;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use texts::Caption;
use texts::Label;

use engine_git::RepositoryWatchImpact;
use gitvane_core::app_update::RELEASE_TAG;
use gitvane_core::remote_repository_events::RepositoryEvents;
use gitvane_terminal::{FindDirection, GridSize, Session, TerminalLinkKind, TerminalPalette};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, Context, Div, Entity, EntityId, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Point, Render,
    ScrollHandle, SharedString, Stateful, StyleRefinement, Subscription, WeakEntity, Window, div,
    px, rgb,
};
use providers::avatar::AvatarFetcher;

use gpui_component::input::{MoveDown, MoveUp};

use crate::atoms::{ActionHandler, FocusRing, SearchInput, split_pane_handle};
use crate::avatar_images;
use crate::copy;
use crate::element_ids::{
    KEY_ESCAPE, TAB_UNAVAILABLE_BODY_ID, TERMINAL_PANEL_SELECTOR, TERMINAL_RESIZE_HANDLE_ID,
};
use crate::jobs::{JobTracking, spawn_tracked_with, track};
use crate::managed::ManagedBackend;
use crate::model::{
    AgentFolders, AgentsScope, ChromeAction, CloneTarget, CommandKind, CommandPalette,
    CommitDrafts, FirstRun, HighlightStep, HostLookupReports, IssueTicket, LocalPullRequestGroup,
    ManagedPage, MergeShortcutKind, PaletteAction, RemoteHealth, RemoteHealthBoard, RemoteStep,
    RepositoryAction, RepositoryChoice, RepositoryDisplay, RepositoryShortcut, RepositorySubview,
    RepositoryTarget, ReviewKey, ReviewMode, ReviewPanes, ReviewSideTab, ReviewTarget,
    ReviewVerdict, SavedAction, SavedKind, SettingsDestination, ShellHistory, ShellNavigation,
    ShellPage, SourceDialogAction, SourceField, SourceForm, SourceKind, SourceState, SplitDrag,
    SplitSide, TabDrag, TabEntry, TabKey, TabModel, TabRect, TabStatus, TaskBase,
    TerminalEndReason, TerminalFolder, TerminalOpenRequest, TerminalPanelAction, TerminalTab,
    TerminalTabId, TerminalTabKind, TerminalTabStatus, TerminalTabs, UnsavedWork, WizardStep,
    default_clone_folder, is_browsable, local_listing_error, repository_display,
    terminal_palette_colors, unavailable_line, unavailable_reason, without_credentials,
};
use crate::molecules::{
    DialogFocus, IssueClick, WindowControlHandler, perform_window_control, window_resize_edges,
};
use crate::organisms::{
    CheckoutQuestion, LfsConsent, PickHandler, RecoveryHandlers, RecoveryNotice, RepositoryTab,
    ReviewAction, TabPressHandler, TabScroll, TabStrip, command_palette, icon_rail,
    leaving_confirmation, repository_recovery, shortcuts_modal, source_dialog, tab_strip,
    terminal_busy_confirmation, terminal_end_message, terminal_paste_confirmation,
    terminal_search_bar, terminal_tab_bar,
};
use crate::picker::{directory_options, picked_paths};
use crate::pull_requests::blocked_credential;
use crate::quit;
use crate::remote::RemoteRuntime;
use crate::runtime::index_ready::IndexSubscription;
use crate::runtime::{RepositoryRuntime, RuntimeFuture, is_remote_path, on_keychain_answer};
use crate::shortcuts::{
    APP_SHELL_CONTEXT, CloseTab, CommitStaged, DiffNextHunk, DiffPreviousHunk, FetchRepository,
    FocusNext, FocusPrev, FocusSearch, MoveCommitDown, MoveCommitUp, MoveTabLeft, MoveTabRight,
    NewTab, OPEN_COMMAND_PALETTE_ID, OpenCommandPalette, OpenSettings, OpenShortcuts, Platform,
    PullRepository, PushRepository, RefreshRepositories, ReviewAllChanges, ReviewApprove,
    ReviewAutoMerge, ReviewComment, ReviewFit, ReviewMarkRead, ReviewMerge, ReviewNextCheckError,
    ReviewNextCommit, ReviewNextFile, ReviewNextPullRequest, ReviewNextStack, ReviewNextThread,
    ReviewPreviousCheckError, ReviewPreviousCommit, ReviewPreviousFile, ReviewPreviousPullRequest,
    ReviewPreviousStack, ReviewPreviousThread, ReviewRequestChanges, ReviewShortcutHelp,
    ReviewShowConstellation, ReviewShowFiles, ReviewShowFit, ReviewSubmit, ReviewToggleCheckWrap,
    ReviewToggleNode, ReviewToggleTree, ShortcutRegistry, ShowAgents, ShowPullRequests,
    ShowRepository, StageSelected, TEXT_FIELD_CONTEXT, TEXT_FIELD_TAB_OWNER_CONTEXT, ToggleBlame,
    ToggleTerminal, ToggleTerminalPanel, UnstageSelected, ZoomIn, ZoomOut, ZoomReset, rebind_keys,
};
use crate::theme;
use crate::views::{
    AccountsRestored, AccountsSettingsRequested, AgentAttachedTerminalOpened,
    AgentChangesRequested, AgentSetupRequested, AgentSetupSettingsRequested,
    AgentTerminalRequested, AgentTicketRequested, AgentWorktreeRequested, AgentsView,
    AiHelpSettingsChanged, AppUpdates, ChecksRequested, DashboardEvent, DashboardView,
    FeedbackView, ForgeCloneEvent, ForgeCloneView, ForgeWizardRequested, IssueRequested,
    LocalPullRequestRequested, ModelSignInRequested, MultiplanReviewRequested, OfflineStateChanged,
    PlanStackRequested, ProviderAccountsChanged, PullRequestPanel, PullRequestsSynced,
    ReleaseFollowUp, RepositoryActionRequested, RepositoryEvent, RepositoryHeader, RepositoryView,
    ReviewEvent, ReviewRequested, ReviewView, RunStoppedAtLimit, SettingsApplied, SettingsClosed,
    SettingsRepairAsked, SettingsView, SpaceSettingsRequested, SpacesView, StatusFooter,
    TerminalFooterSummary, TerminalPasteRequest, TerminalView, TerminalViewEvent,
    any_window_visible,
};
use shared_errors::Error;
use shared_types::endpoint::is_remote_endpoint;
use shared_types::provider::ProviderKind;
use shared_types::remote_clone::RemoteCloneRequest;
use shared_types::remote_connect::{
    RemoteDirectoryListing, RemoteDirectoryRequest, RemoteDisconnectReason, RemoteRepositoryEvent,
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
use workspace_runtime::operational_settings::{
    InterfaceZoom, app_settings, update_app_settings, zoom_interface,
};
use workspace_runtime::pull_request_sync_coordinator::{ProviderState, SaasState, SyncEvent};
use workspace_runtime::recent_repositories::{RemoteRecentTarget, remote_recent_target};

const WORKSPACE_TAB_SURFACE: &str = "graph";
const LOCAL_REVIEW_SURFACE_PREFIX: &str = "localReview:";
const TAB_ID_PREFIX: &str = "tab-";

enum ReviewOrigin {
    Tab(TabKey),
    Page(ShellPage),
}

enum Leaving {
    Tab(TabKey),
    Review(TabKey),
    Step(TabKey, Box<ReviewTarget>),
    Quit,
}

struct PendingLeave {
    target: Leaving,
    given_up: Vec<EntityId>,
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

    fn is_lore(&self, cx: &App) -> bool {
        self.view().is_some_and(|view| view.read(cx).kind().is_lore())
    }

    fn review_key(&self) -> Option<(String, u64)> {
        match &self.body {
            TabBody::Review { key, .. } => Some((key.remote_id().to_owned(), key.number())),
            TabBody::Repository { .. } => None,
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
    leaving: Option<PendingLeave>,
    asking_before_quit: bool,
    trust: trust::FolderTrust,
    clone_address: String,
    review_panes: Entity<ReviewPanes>,
    session_save_failed: bool,
    saved_session: Option<WorkspaceSession>,
    session_writer: Arc<tabs::SessionWriter>,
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
    pending_feedback_capture_arm: bool,
    clone_target_focus: FocusRing,
    source_focus: FocusHandle,
    identity_dialog: Option<commit_identity::IdentityDialog>,
    identity_focus: FocusHandle,
    focus_source: bool,
    settings: Option<Entity<SettingsView>>,
    updates: Option<Entity<AppUpdates>>,
    spaces: Option<Entity<SpacesView>>,
    focus_settings: bool,
    agents: Option<Entity<AgentsView>>,
    focus_agents: bool,
    tab_agents: Option<(PathBuf, usize)>,
    run_states: Vec<(AgentRunId, &'static str)>,
    terminal_host_agent: Option<PathBuf>,
    agent_folders: AgentFolders,
    store: Option<Arc<SqlStore>>,
    backend: Option<ManagedBackend>,
    account_watch: Option<gpui::Task<()>>,
    notices: notifications::NoticeState,
    palette: CommandPalette,
    palette_scroll: ScrollHandle,
    palette_input: Option<SearchInput>,
    palette_return_focus: Option<FocusHandle>,
    palette_search: Option<IndexSubscription>,
    palette_ranking: Option<gpui::Task<()>>,
    palette_debounce: Option<gpui::Task<()>>,
    palette_watch: Vec<gpui::Subscription>,
    terminal: terminal::TerminalPanelState,
    lfs_questions: Vec<CheckoutQuestion>,
    lfs_consent: Option<LfsConsent<CheckoutQuestion>>,
    lore_consent: Option<LfsConsent<(String, RemoteCloneRequest)>>,
    remote_lfs_fills: HashMap<PathBuf, lfs_questions::WaitingRemoteLfs>,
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
            Err(error) => {
                push_note(&messages, copy::AVATAR_CLIENT_UNAVAILABLE, Some(error.to_string()), cx)
            }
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
            leaving: None,
            asking_before_quit: false,
            trust: trust::FolderTrust::new(cx),
            clone_address: String::new(),
            review_panes: cx.new(|_| ReviewPanes::default()),
            session_save_failed: false,
            saved_session: None,
            session_writer: Arc::default(),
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
            pending_feedback_capture_arm: false,
            clone_target_focus: FocusRing::default(),
            source_focus: cx.focus_handle(),
            identity_dialog: None,
            identity_focus: cx.focus_handle(),
            focus_source: false,
            settings: None,
            updates: None,
            spaces: None,
            focus_settings: false,
            agents: None,
            focus_agents: false,
            tab_agents: None,
            run_states: Vec::new(),
            terminal_host_agent: None,
            agent_folders: AgentFolders::default(),
            store: None,
            backend: None,
            account_watch: None,
            notices: notifications::NoticeState::default(),
            palette: CommandPalette::default(),
            palette_scroll: ScrollHandle::new(),
            palette_input: None,
            palette_return_focus: None,
            palette_search: None,
            palette_ranking: None,
            palette_debounce: None,
            palette_watch: Vec::new(),
            terminal: terminal::TerminalPanelState::new(cx),
            lfs_questions: Vec::new(),
            lfs_consent: None,
            lore_consent: None,
            remote_lfs_fills: HashMap::new(),
        }
    }

    pub fn with_repository(mut self, runtime: RepositoryRuntime, cx: &mut Context<Self>) -> Self {
        self.follow_keychain(cx);
        cx.subscribe(&self.dashboard, |this, _, event: &DashboardEvent, cx| match event {
            DashboardEvent::Opened(path) => {
                this.open_repository(path.clone(), cx);
                if path.to_str().is_some_and(is_remote_endpoint)
                    && std::mem::take(&mut this.return_to_clone)
                {
                    this.return_to_clone_dialog(path, cx);
                }
            }
            DashboardEvent::ForeignOwner { requested, refused, owner, trust } => {
                let (refused, owner, trust) = (refused.clone(), owner.clone(), trust.clone());
                this.ask_trust(requested, refused, owner, trust, None, cx);
            }
            DashboardEvent::OpenedRemote { endpoint, reconnect } => {
                this.open_remote_repository(endpoint.clone(), reconnect.clone(), cx);
                if std::mem::take(&mut this.return_to_clone) {
                    this.return_to_clone_dialog(endpoint, cx);
                }
            }
            DashboardEvent::NewLoreServer { server, request } => {
                this.ask_about_lore_server(server, (**request).clone(), cx)
            }
            DashboardEvent::OpenClone => this.open_source_dialog(SourceKind::Clone, cx),
            DashboardEvent::ConnectAccount => {
                this.open_settings(SettingsDestination::Managed(ManagedPage::GitAccounts), cx)
            }
            DashboardEvent::ShowPullRequests => this.select_page(ShellPage::PullRequests, cx),
            DashboardEvent::ShowProgramme(id) => {
                this.update_pull_requests(cx, |panel, cx| panel.open_programme(id, cx))
            }
            DashboardEvent::ShowReview(target) => this.open_review((**target).clone(), cx),
            DashboardEvent::ShowAgents(run) => this.show_agent_run(*run, None, cx),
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
                this.relink_open_repositories(cx);
                this.reload_unavailable_reviews(cx);
            })
            .detach();
            cx.subscribe(&panel, |this, _, _: &PullRequestsSynced, cx| {
                for view in this.tabs.tabs().iter().filter_map(OpenRepository::review) {
                    view.update(cx, |view, cx| view.pull_requests_synced(cx));
                }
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
                        this.open_checked_repository(PathBuf::from(path), cx, |_, _| {})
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
            cx.subscribe(&panel, |this, _, event: &ChecksRequested, cx| {
                this.open_checks(event.0.clone(), cx)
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
        self.load_terminal_panel_height(cx);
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
                            push_failure(&messages, copy::REVIEW_SYNC_FAULT, &error, cx);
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
                    shell.follow_connection_loss(&event, cx);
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
            self.carry_draft(index, &path, cx);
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

    fn carry_draft(&self, index: usize, successor: &Path, cx: &mut Context<Self>) {
        let Some(open) = self.tabs.get(index) else { return };
        if let Some(view) = open.view() {
            view.update(cx, |view, _| view.keep_draft());
        }
        if let Some(previous) = open.path() {
            self.drafts.borrow_mut().relocate(previous, successor);
        }
    }

    fn follow_connection_loss(&self, event: &RemoteRepositoryEvent, cx: &mut Context<Self>) {
        let session = event.session_id().as_str().to_owned();
        let key = MessageKey::bare(&session, MessageKind::RemoteConnectionLost);
        let (summary, detail) = match event.event() {
            RemoteRepositoryEventKind::Disconnected {
                reason: RemoteDisconnectReason::TransportLost,
                cause,
            } => (copy::REMOTE_CONNECTION_LOST, cause.as_ref().map(copy::remote_loss_detail)),
            RemoteRepositoryEventKind::ReconnectFailed { detail }
                if self.has_tab_on_host(event.endpoint()) =>
            {
                (copy::REMOTE_RECONNECT_FAILED, Some(detail.clone()))
            }
            RemoteRepositoryEventKind::Reconnected { .. }
                if !self.has_tab_on_host(event.endpoint()) =>
            {
                return self.messages.update(cx, |messages, cx| messages.dismiss_key(&key, cx));
            }
            _ => return,
        };
        let Some(remote) = self.remote_runtime() else { return };
        let action = ToastAction::new(copy::COMMON_RECONNECT, move |_, _| {
            remote.reconnection().retry_now(&session)
        });
        self.messages.update(cx, |messages, cx| {
            messages.push_keyed_with_action(key, summary, detail, action, cx)
        });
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
                push_note(&messages, copy::REMOTE_WATCH_STOPPED, None, cx);
            }
        });
        let jobs = self.dashboard.read(cx).jobs().clone();
        let action = action.tracked(jobs, copy::JOB_REWATCHING_REMOTE);
        self.messages.update(cx, |messages, cx| {
            messages.push_keyed_with_action(key, copy::REMOTE_WATCH_STOPPED, Some(name), action, cx)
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
        self.load_palette_uses(&store, cx);
        self.watch_account_hints(&backend, cx);
        self.watch_token_expiry(cx);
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
            let host_agent = agents.read(cx).host_run_active();
            if this.terminal_host_agent != host_agent {
                this.terminal_host_agent = host_agent;
                cx.notify();
            }
            let mut folders = this.agent_folders.clone();
            folders.learn(agents.read(cx).run_folders());
            if this.agent_folders != folders {
                this.agent_folders = folders;
                cx.notify();
            }
            let runs = agents.read(cx).run_rows();
            if let SourceState::Ready(rows) = &runs {
                let states = rows.iter().map(|row| (row.id, row.state_label)).collect();
                if this.run_states != states {
                    this.run_states = states;
                    for view in this.open_repository_views() {
                        view.update(cx, |view, cx| view.agent_runs_changed(cx));
                    }
                }
            }
            this.dashboard.update(cx, |dashboard, cx| dashboard.set_agent_runs(runs, cx));
        })
        .detach();
        self.spaces =
            backend.space_backend().map_err(|error| tracing::warn!(%error)).ok().map(|spaces| {
                if let Some(runtime) = &self.repository_runtime {
                    runtime.share_code_with(spaces.clone());
                }
                cx.new(|cx| SpacesView::new(spaces, jobs.clone(), messages.clone(), cx))
            });
        if let Some(spaces) = &self.spaces {
            cx.subscribe(spaces, |this, _, event: &SpaceSettingsRequested, cx| {
                this.open_settings(SettingsDestination::Managed(event.0), cx)
            })
            .detach();
        }
        if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned()
            && let Some(spaces) = self.spaces.clone()
        {
            panel.update(cx, |panel, cx| panel.attach_spaces(spaces, cx));
        }
        self.sync_space_repository(cx);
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
        cx.subscribe(&settings, |this, _, _: &AiHelpSettingsChanged, cx| {
            this.ai_help_settings_changed(cx)
        })
        .detach();
        cx.subscribe(&settings, |this, _, _: &AgentSetupRequested, cx| {
            if let Some(agents) = this.agents.clone() {
                agents.update(cx, |agents, cx| agents.open_setup(cx));
            }
            this.select_repository_agents(cx);
        })
        .detach();
        cx.subscribe(&settings, |this, _, _: &ForgeWizardRequested, cx| {
            this.open_forge_clone(Some(WizardStep::Welcome), cx)
        })
        .detach();
        cx.subscribe(&settings, |this, _, _: &SettingsRepairAsked, cx| {
            this.select_page(ShellPage::Settings, cx)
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
        cx.subscribe(&agents, |this, _, event: &ModelSignInRequested, cx| {
            let page = SettingsDestination::Managed(ManagedPage::ModelProviders);
            this.open_settings(page, cx);
            if let (Some(settings), Some(request)) = (this.settings.clone(), &event.0) {
                settings.update(cx, |settings, cx| settings.run_managed(request.command(), cx));
            }
        })
        .detach();
        cx.subscribe(&agents, |this, _, _: &RunStoppedAtLimit, cx| {
            if let Some(settings) = this.settings.clone() {
                settings.update(cx, |settings, cx| settings.offer_limit_switch(cx));
            }
        })
        .detach();
        cx.subscribe(&agents, |this, _, event: &AgentTerminalRequested, cx| {
            let name = Some(event.name.clone());
            this.open_terminal_at(&event.repository, event.directory.clone(), name, cx);
            this.sync_terminal_footer(cx)
        })
        .detach();
        cx.subscribe(&agents, |this, _, event: &AgentAttachedTerminalOpened, cx| {
            let tab = (event.name.clone(), event.kind);
            this.show_attached_terminal(event.session.clone(), tab, cx)
        })
        .detach();
        cx.subscribe(&agents, |this, _, event: &ReleaseFollowUp, cx| {
            this.follow_release(event, cx)
        })
        .detach();
        cx.subscribe(&agents, |this, _, event: &AgentTicketRequested, cx| {
            this.open_run_ticket(event, cx)
        })
        .detach();
        cx.subscribe(&agents, |this, _, event: &LocalPullRequestRequested, cx| {
            let (opened, id) = (event.path.clone(), event.id.clone());
            this.open_checked_repository(event.path.clone(), cx, move |shell, cx| {
                shell.open_local_pull_request(&opened, id, cx)
            });
        })
        .detach();
        cx.subscribe(&agents, |this, _, event: &AgentChangesRequested, cx| {
            this.open_run_changes(event, cx)
        })
        .detach();
        cx.subscribe(&agents, |this, _, event: &AgentWorktreeRequested, cx| {
            this.open_checked_repository(event.0.clone(), cx, |_, _| {})
        })
        .detach();
        self.settings = Some(settings);
        for view in self.open_repository_views() {
            view.update(cx, |view, cx| view.attach_agents(agents.clone(), cx));
        }
        self.agents = Some(agents);
        cx.observe(&self.dashboard, |this, _, cx| this.sync_recent_repositories(cx)).detach();
        self.sync_agent_repositories(cx);
        self.sync_recent_repositories(cx);
        self.store = Some(store_handle);
        Self::ask_before_termination(cx);
        cx.on_app_quit(|shell, _| {
            shell.write_session_before_quit();
            std::future::ready(())
        })
        .detach();
        self.backend = Some(shared_backend);
        if let Some(settings) = self.stored_settings(cx) {
            self.apply_footer_settings(&settings, cx);
        }
        cx.observe(&self.feedback, |this, feedback, cx| {
            let open = feedback.read(cx).is_open();
            this.set_terminal_redacted(open, cx);
            if open && feedback.update(cx, |feedback, _| feedback.take_capture_wanted()) {
                this.pending_feedback_capture_arm = true;
            }
        })
        .detach();
        self
    }

    pub fn watch_updates(&mut self, cx: &mut Context<Self>) {
        let wanted = RELEASE_TAG.is_some() || cfg!(target_os = "macos");
        let (true, Some(store)) = (wanted, self.store.clone()) else {
            return;
        };
        let (jobs, handle) = {
            let dashboard = self.dashboard.read(cx);
            (dashboard.jobs().clone(), dashboard.runtime_handle())
        };
        let messages = self.messages.clone();
        let updates = cx.new(|cx| AppUpdates::new(RELEASE_TAG, store, handle, jobs, messages, cx));
        self.footer.update(cx, |footer, cx| footer.attach_updates(updates.clone(), cx));
        if let Some(settings) = &self.settings {
            settings.update(cx, |settings, cx| settings.attach_updates(updates.clone(), cx));
        }
        self.updates = Some(updates);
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

    fn show_agent_run(
        &mut self,
        run: AgentRunId,
        thread: Option<shared_types::agent_bus::BusThreadId>,
        cx: &mut Context<Self>,
    ) {
        if let Some(agents) = &self.agents {
            agents.update(cx, |view, cx| match thread {
                Some(thread) => view.show_thread(run, thread, cx),
                None => view.show_run(run, cx),
            });
        }
        self.select_page(ShellPage::Agents, cx);
    }

    fn close_review(&mut self, key: &TabKey, cx: &mut Context<Self>) {
        self.close_review_leaving(key, Vec::new(), cx);
    }

    fn close_review_leaving(
        &mut self,
        key: &TabKey,
        given_up: Vec<EntityId>,
        cx: &mut Context<Self>,
    ) {
        let origin = self.review_origins.remove(key);
        self.close_tab_for(key, given_up, cx);
        if self.tabs.index_of(key).is_some() {
            self.review_origins.extend(origin.map(|origin| (key.clone(), origin)));
            if let Some(pending) = &mut self.leaving {
                pending.target = Leaving::Review(key.clone());
            }
            return;
        }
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

    fn ai_help_settings_changed(&mut self, cx: &mut Context<Self>) {
        for view in self.tabs.tabs().iter().filter_map(OpenRepository::view) {
            view.update(cx, |view, cx| view.load_ai_help_off(cx));
        }
    }

    fn follow_keychain(&mut self, cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        let ask_again = ToastAction::new(copy::COMMON_ASK_AGAIN, move |_, cx| {
            if let Some(shell) = shell.upgrade() {
                shell.update(cx, |shell, cx| shell.ask_keychain_again(cx));
            }
        });
        let shell = cx.weak_entity();
        let set_aside = ToastAction::new(copy::KEYCHAIN_SET_ASIDE, move |_, cx| {
            if let Some(shell) = shell.upgrade() {
                shell.update(cx, |shell, cx| shell.set_sign_ins_aside(cx));
            }
        });
        self.messages
            .update(cx, |messages, _| messages.offer_keychain_actions(ask_again, set_aside));
        on_keychain_answer(cx, Self::reread_accounts);
    }

    fn ask_keychain_again(&mut self, cx: &mut Context<Self>) {
        if let Some(runtime) = &self.repository_runtime {
            let asking = runtime.ask_keychain_again();
            self.follow_keychain_retry(asking, cx);
        }
    }

    fn set_sign_ins_aside(&mut self, cx: &mut Context<Self>) {
        if let Some(runtime) = &self.repository_runtime {
            let moving = runtime.set_sign_ins_aside();
            self.follow_keychain_retry(moving, cx);
        }
    }

    fn follow_keychain_retry(&mut self, retry: RuntimeFuture<()>, cx: &mut Context<Self>) {
        let jobs = self.dashboard.read(cx).jobs().clone();
        let messages = self.messages.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            let asked =
                track(&jobs, &messages, copy::JOB_RESTORING_PROVIDER_ACCOUNTS, retry, cx).await;
            if let Err(error) = asked {
                push_failure(&messages, copy::PR_RESTORE_FAILED, &error, cx);
            }
        })
        .detach();
    }

    fn reread_accounts(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = &self.repository_runtime else {
            return;
        };
        let reading = runtime.reread_provider_accounts();
        let jobs = self.dashboard.read(cx).jobs().clone();
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let read =
                track(&jobs, &messages, copy::JOB_RESTORING_PROVIDER_ACCOUNTS, reading, cx).await;
            messages.update(cx, |messages, cx| match read {
                Ok(listing) => match blocked_credential(&listing) {
                    Some(reason) => messages.push_keychain(reason, cx),
                    None => messages.dismiss_group(KEYCHAIN_GROUP, cx),
                },
                Err(error) => messages.push_error(copy::PR_RESTORE_FAILED, &error, cx),
            });
            if let Some(shell) = this.upgrade() {
                shell.update(cx, |shell, cx| shell.provider_accounts_changed(cx));
            }
        })
        .detach();
    }

    fn reload_unavailable_reviews(&self, cx: &mut Context<Self>) {
        for view in self.tabs.tabs().iter().filter_map(OpenRepository::review) {
            view.update(cx, |view, cx| view.reload_if_unavailable(cx));
        }
    }

    fn forget_removed_copies(&self, cx: &mut Context<Self>) {
        let Some(runtime) = &self.repository_runtime else {
            return;
        };
        let forgetting = runtime.forget_removed_copies();
        let messages = self.messages.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Err(error) = forgetting.await {
                push_failure(&messages, copy::STORED_COPY_SWEEP_FAILED, &error, cx);
            }
        })
        .detach();
    }

    fn provider_accounts_changed(&mut self, cx: &mut Context<Self>) {
        self.forget_removed_copies(cx);
        if let Some(backend) = self.backend.clone() {
            self.watch_account_hints(&backend, cx);
        }
        self.check_token_expiry(cx);
        self.relink_open_repositories(cx);
        self.reload_unavailable_reviews(cx);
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
        let relabel = crate::language::apply(settings.general.language);
        theme::apply(&settings.appearance, cx);
        if relabel {
            self.rebuild_texts(cx);
        }
        self.refresh_terminal_palette(cx);
        self.refresh_terminal_font_size(cx);
        self.set_terminal_ask_before_multiline_paste(
            settings.general.ask_before_multiline_paste,
            cx,
        );
        self.apply_footer_settings(&settings, cx);
        self.last_clone_folder = settings.clone_folder.clone();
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

    pub fn rebuild_texts(&self, cx: &mut Context<Self>) {
        for view in self.open_repository_views() {
            view.update(cx, |view, cx| view.reload(cx));
        }
        for review in self.tabs.tabs().iter().filter_map(OpenRepository::review) {
            review.update(cx, |review, cx| review.refresh(cx));
        }
        self.dashboard.update(cx, |dashboard, cx| dashboard.rebuild_texts(cx));
        if let Some(agents) = &self.agents {
            agents.update(cx, |agents, cx| agents.reload(cx));
        }
        if let Some(spaces) = &self.spaces {
            spaces.update(cx, |spaces, cx| spaces.reload(cx));
        }
    }

    fn apply_footer_settings(&self, settings: &AppSettings, cx: &mut Context<Self>) {
        let show = settings.performance.show_engine_metrics;
        self.footer.update(cx, |footer, cx| footer.set_show_engine_metrics(show, cx));
        if let Some(updates) = &self.updates {
            let automatic = settings.version_check.automatic;
            updates.update(cx, |updates, cx| updates.set_automatic(automatic, cx));
        }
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
                Err(error) => shell.report(copy::COMMON_THE_SETTING_COULD_NOT_BE_SAVED, error, cx),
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

    fn report(&self, summary: impl Into<Label>, error: Error, cx: &mut Context<Self>) {
        let detail = match error.validation_reason() {
            Some(reason) => reason.to_owned(),
            None => crate::messages::failure_detail(&error),
        };
        push_note(&self.messages, summary, Some(detail), cx);
    }

    fn report_lines(&self, summary: impl Into<Caption>, lines: &[String], cx: &mut Context<Self>) {
        let summary: Caption = summary.into();
        self.messages.update(cx, |messages, cx| {
            messages.push_lines(MessageSeverity::Error, summary, lines, cx)
        });
    }

    fn refresh_settings_target(&mut self, cx: &mut Context<Self>) {
        let open = self.tabs.active().filter(|tab| !tab.is_lore(cx));
        let open = open.and_then(|_| self.open_path()).map(Path::to_path_buf);
        let resolved = match (&self.repository_runtime, open.as_deref()) {
            (Some(_), Some(path)) if is_remote_path(path) => Ok(RepositoryTarget::Remote),
            (Some(runtime), Some(path)) => {
                runtime.common_directory(path).map(RepositoryTarget::Resolved)
            }
            _ => Ok(RepositoryTarget::None),
        };
        let Some(settings) = &self.settings else {
            return;
        };
        let repository = match &resolved {
            Ok(RepositoryTarget::Resolved(_)) => open.clone(),
            _ => None,
        };
        let open_repositories = self
            .tabs
            .tabs()
            .iter()
            .filter(|tab| !tab.is_lore(cx))
            .filter_map(|tab| tab.path())
            .filter(|path| !is_remote_path(path))
            .map(Path::to_path_buf)
            .collect();
        settings.update(cx, |settings, cx| {
            settings.set_open_repositories(open_repositories);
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

    fn open_checks(&mut self, target: ReviewTarget, cx: &mut Context<Self>) {
        let key = TabKey::Review(target.key());
        self.open_review(target, cx);
        let opened = self.tabs.index_of(&key).and_then(|index| self.tabs.get(index));
        if let Some(view) = opened.and_then(OpenRepository::review).cloned() {
            view.update(cx, |view, cx| {
                view.handle(ReviewAction::SelectSideTab(ReviewSideTab::Checks), cx)
            });
        }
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
            ReviewEvent::Cleared => this.resume_leaving(None, cx),
            ReviewEvent::Discarded => this.resume_leaving(Some(review.entity_id()), cx),
            ReviewEvent::Kept => {
                this.leaving = None;
                withdraw_install(cx);
            }
            ReviewEvent::OpenRepository => this.open_repository_picker(cx),
            ReviewEvent::ShowRepository(repository) => this.show_repository(repository, cx),
            ReviewEvent::OpenReview(target) => this.open_review(target.clone(), cx),
            ReviewEvent::StepReview(target) => this.step_review(&event_key, target.clone(), cx),
            ReviewEvent::OpenAgentRun { run, thread } => {
                this.show_agent_run(*run, thread.clone(), cx)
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
        self.step_review_leaving(from, target, Vec::new(), cx);
    }

    fn step_review_leaving(
        &mut self,
        from: &TabKey,
        target: ReviewTarget,
        given_up: Vec<EntityId>,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.tabs.index_of(from)
            && self.keeps_open_work(index, &given_up, cx)
        {
            let target = Leaving::Step(from.clone(), Box::new(target));
            self.leaving = Some(PendingLeave { target, given_up });
            return;
        }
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
        self.close_tab_for(from, given_up, cx);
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
        failure: ::texts::Text,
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

    fn open_preview_tab(
        &mut self,
        tab: Option<PathBuf>,
        number: u64,
        review: &Entity<ReviewView>,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = tab.filter(|path| self.tabs.index_of_path(path).is_some()) else {
            return push_note(&self.messages, copy::REVIEW_PREVIEW_REPOSITORY_CLOSED, None, cx);
        };
        let tab = self.tabs.index_of_path(&path).and_then(|index| self.tabs.get(index));
        if tab.is_some_and(|tab| tab.view().is_none()) {
            let previous = self.active_tab_key();
            let review = review.clone();
            let opened = path.clone();
            return self.open_checked_repository(path, cx, move |shell, cx| {
                shell.reactivate(previous, cx);
                shell.attach_preview(&opened, number, &review, cx);
            });
        }
        self.attach_preview(&path, number, review, cx);
    }

    fn attach_preview(
        &mut self,
        path: &Path,
        number: u64,
        review: &Entity<ReviewView>,
        cx: &mut Context<Self>,
    ) {
        let tab = self.tabs.index_of_path(path).and_then(|index| self.tabs.get(index));
        if let Some(view) = tab.and_then(OpenRepository::view).cloned() {
            view.update(cx, |view, cx| view.open_preview(number, cx));
            review.update(cx, |review, cx| review.attach_repository(view, cx));
        }
    }

    fn prepare_worktree_run(&mut self, base: TaskBase, cx: &mut Context<Self>) {
        if let Some(agents) = &self.agents {
            agents.update(cx, |view, cx| view.prepare_task(base, cx));
        }
        self.select_repository_agents(cx);
    }

    fn give_to_agent(&mut self, ticket: &IssueTicket, cx: &mut Context<Self>) {
        if let Some(agents) = &self.agents {
            agents.update(cx, |view, cx| view.prepare_ticket(ticket, cx));
        }
        self.select_repository_agents(cx);
    }

    fn open_run_ticket(&mut self, event: &AgentTicketRequested, cx: &mut Context<Self>) {
        let (opened, key) = (event.repository.clone(), event.key.clone());
        if let Some(issue) = event.describe.clone() {
            if let Some(view) = self.tab_view(&opened) {
                view.update(cx, |view, cx| view.describe_for_ticket(issue, cx));
                return;
            }
            if let Some(agents) = &self.agents {
                agents.update(cx, |view, cx| view.describe_ticket(&opened, &key, None, cx));
            }
            self.open_checked_repository(event.repository.clone(), cx, move |shell, cx| {
                shell.select_repository_agents(cx);
                if let Some(view) = shell.tab_view(&opened) {
                    view.update(cx, |view, cx| view.describe_for_ticket(issue, cx));
                }
            });
            return;
        }
        self.open_checked_repository(event.repository.clone(), cx, move |shell, cx| {
            if let Some(view) = shell.tab_view(&opened) {
                view.update(cx, |view, cx| {
                    view.open_issue(&key, IssueClick::Navigate, Point::default(), cx)
                });
            }
        });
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
            .filter(|(open, _)| open.view().is_some() && !open.is_lore(cx))
            .filter(|(open, path)| {
                if path.to_str().is_some_and(is_remote_endpoint) {
                    return seen.insert(path.to_path_buf());
                }
                match runtime.common_directory(path) {
                    Ok(common) => seen.insert(common),
                    Err(error) => {
                        failures.push((open.label.to_string(), error));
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
                        let refused = local_listing_error(&loaded);
                        failures.extend(refused.map(|error| (label.clone(), error)));
                        groups.extend(LocalPullRequestGroup::of(path, label, &loaded));
                    }
                    Err(error) => failures.push((label, error)),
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
                for (label, error) in failures {
                    let summary =
                        Label::sentence(move || copy::local_pull_requests_failed_in(&label));
                    shell.report(summary, error, cx);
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

    fn automatic_fetch_tick(
        &mut self,
        settings: shared_errors::Result<AppSettings>,
        network: workspace_runtime::automatic_fetch::NetworkMetering,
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
        if any_window_visible(cx) {
            for view in &views {
                view.update(cx, |view, cx| view.refresh_fetch_status(cx));
            }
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
            state.blocked
                || state.running
                || state.refused.is_some()
                || state.asked.is_some()
                || live.contains(key)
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
            network,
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
            this.notices.set_window_in_front(window.is_window_active());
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
        self.follow_notifications(window, cx);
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
                let network = cx
                    .background_spawn(async {
                        workspace_runtime::automatic_fetch::network_metering()
                    })
                    .await;
                shell.update(cx, |shell, cx| shell.automatic_fetch_tick(settings, network, cx));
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

    fn shown_page(&self) -> ShellPage {
        match self.navigation.page() {
            ShellPage::Workspace if self.tabs.is_empty() => ShellPage::Dashboard,
            page => page,
        }
    }

    fn sync_dashboard_refresh(&self, cx: &Context<Self>) {
        let suspended = self.shown_page() != ShellPage::Dashboard;
        self.dashboard.read(cx).set_refresh_suspended(suspended);
    }

    fn show_page(&mut self, cx: &mut Context<Self>) {
        if self.navigation.page() != ShellPage::Settings
            && let Some(settings) = &self.settings
        {
            settings.update(cx, |settings, cx| settings.leave(cx));
        }
        self.sync_dashboard_refresh(cx);
        let active = self.repository_view().map(|view| view.entity_id());
        for view in self.open_repository_views() {
            let background = Some(view.entity_id()) != active;
            view.update(cx, |view, cx| view.set_background(background, cx));
        }
        if let Some(review) = self.tabs.active().and_then(OpenRepository::review) {
            review.update(cx, |review, cx| review.load_waiting(cx));
        }
        if self.navigation.page() == ShellPage::Workspace
            && let Some(view) = self.repository_view().cloned()
        {
            view.update(cx, |view, cx| view.load_identity(cx));
        }
        self.focus_settings = self.navigation.page() == ShellPage::Settings;
        self.sync_agents_surface(cx);
    }

    fn agents_scope_shown(&self, cx: &App) -> Option<AgentsScope> {
        match self.shown_page() {
            ShellPage::Agents => Some(AgentsScope::AllRepositories),
            ShellPage::Workspace => self
                .repository_view()
                .filter(|view| view.read(cx).subview() == RepositorySubview::Agents)
                .map(|_| AgentsScope::Repository),
            ShellPage::Dashboard | ShellPage::PullRequests | ShellPage::Settings => None,
        }
    }

    fn sync_agents_surface(&mut self, cx: &mut Context<Self>) {
        let scope = self.agents_scope_shown(cx);
        self.focus_agents = scope.is_some();
        if let Some(agents) = &self.agents {
            agents.update(cx, |view, cx| {
                if let Some(scope) = scope {
                    view.set_scope(scope, cx);
                }
                view.set_shown(scope.is_some(), cx);
            });
        }
        cx.notify();
    }

    fn sync_recent_repositories(&mut self, cx: &mut Context<Self>) {
        let Some(agents) = &self.agents else {
            return;
        };
        let recent = self
            .dashboard
            .read(cx)
            .every_recent()
            .into_iter()
            .filter(|row| !is_remote_endpoint(&row.path))
            .map(|row| RepositoryChoice { path: PathBuf::from(row.path), label: row.title })
            .collect();
        let jujutsu = self.dashboard.read(cx).jujutsu_paths();
        agents.update(cx, |view, cx| {
            view.set_jujutsu_repositories(jujutsu, cx);
            view.set_recent_repositories(recent, cx)
        });
    }

    fn select_repository_agents(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.repository_view().cloned() else {
            return self.select_page(ShellPage::Agents, cx);
        };
        view.update(cx, |view, cx| view.show_subview(RepositorySubview::Agents, cx));
        self.select_page(ShellPage::Workspace, cx);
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
        if let Some(agents) = self.agents.clone() {
            view.update(cx, |view, cx| view.attach_agents(agents, cx));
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
            RepositoryEvent::Open(path) => {
                this.open_checked_repository(path.clone(), cx, |_, _| {})
            }
            RepositoryEvent::OpenSubmodule(path) => {
                let parent = view.read(cx).parent_identity();
                let child = path.clone();
                this.open_checked_repository(path.clone(), cx, move |this, cx| {
                    this.link_parent(&child, parent, cx)
                });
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
            RepositoryEvent::OpenChecks(target) => this.open_checks(target.clone(), cx),
            RepositoryEvent::OpenAgentRun(run) => this.show_agent_run(*run, None, cx),
            RepositoryEvent::SubviewChanged => this.sync_agents_surface(cx),
            RepositoryEvent::RunAgentOnWorktree(base) => {
                this.prepare_worktree_run(base.clone(), cx)
            }
            RepositoryEvent::OpenTerminal(directory) => {
                this.open_terminal_at(&watched, directory.clone(), None, cx)
            }
            RepositoryEvent::WorktreeRemoving(directory) => {
                this.close_terminal_tabs_for_repository(directory, cx);
                cx.notify();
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
            RepositoryEvent::OpenAiHelpSettings => {
                this.open_settings(SettingsDestination::Managed(ManagedPage::AiHelp), cx)
            }
            RepositoryEvent::GiveToAgent(ticket) => this.give_to_agent(ticket, cx),
            RepositoryEvent::TicketDescribed { repository, key, description } => {
                if let Some(agents) = &this.agents {
                    agents.update(cx, |view, cx| {
                        view.describe_ticket(repository, key, description.clone(), cx)
                    });
                }
            }
            RepositoryEvent::PickRepository => {
                this.dashboard.update(cx, |dashboard, cx| dashboard.pick_and_open(cx))
            }
            RepositoryEvent::RemoveRecent(path) => this.remove_unavailable(PathBuf::from(path), cx),
            RepositoryEvent::WorkingTreeChanged => {
                this.dashboard.read(cx).refresh_path(watched.display().to_string())
            }
            RepositoryEvent::Pushed(pushed) => this.follow_push(pushed.clone(), cx),
            RepositoryEvent::Cleared => this.resume_leaving(None, cx),
            RepositoryEvent::Discarded => this.resume_leaving(Some(view.entity_id()), cx),
            RepositoryEvent::Kept => {
                this.leaving = None;
                withdraw_install(cx);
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
            return self.open_checked_repository(path, cx, |_, _| {});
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

    fn follow_release(&mut self, event: &ReleaseFollowUp, cx: &mut Context<Self>) {
        match event {
            ReleaseFollowUp::Conflict { path, request } => {
                let (opened, request) = (path.clone(), request.as_ref().clone());
                self.open_checked_repository(path.clone(), cx, move |shell, cx| {
                    if let Some(view) = shell.tab_view(&opened) {
                        view.update(cx, |view, cx| view.open_release_conflict(request, cx));
                    }
                });
            }
            ReleaseFollowUp::PullRequest { path, source, target } => {
                let opened = path.clone();
                let (source, target) = (source.clone(), target.clone());
                self.open_checked_repository(path.clone(), cx, move |shell, cx| {
                    if let Some(view) = shell.tab_view(&opened) {
                        view.update(cx, |view, cx| {
                            view.open_release_pull_request(source, target, cx)
                        });
                    }
                });
            }
        }
    }

    fn open_run_changes(&mut self, event: &AgentChangesRequested, cx: &mut Context<Self>) {
        let (opened, target) = (event.repository.clone(), event.target.clone());
        self.open_checked_repository(event.repository.clone(), cx, move |shell, cx| {
            if let Some(view) = shell.tab_view(&opened) {
                view.update(cx, |view, cx| view.show_changes(target, cx));
            }
        });
    }

    fn tab_view(&self, path: &Path) -> Option<Entity<RepositoryView>> {
        let index = self.tabs.index_of_path(path)?;
        self.tabs.get(index).and_then(OpenRepository::view).cloned()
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
        match self.shown_page() {
            ShellPage::Dashboard => {
                self.dashboard.update(cx, |dashboard, cx| dashboard.focus_search(window, cx))
            }
            ShellPage::PullRequests => {
                if let Some(panel) = self.dashboard.read(cx).pull_request_panel().cloned() {
                    panel.update(cx, |panel, cx| panel.focus_search(window, cx));
                }
            }
            ShellPage::Workspace if self.agents_scope_shown(cx).is_none() => {
                self.repository_shortcut(RepositoryShortcut::FocusSearch, cx)
            }
            ShellPage::Workspace | ShellPage::Agents => {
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
            PaletteAction::SplitChanges => {
                if let Some(view) = self.repository_view() {
                    view.update(cx, |view, cx| view.open_split(cx));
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
            PaletteAction::Operation(action) => {
                if let Some(view) = self.repository_view() {
                    view.update(cx, |view, cx| view.operation_action(action, cx));
                    self.select_page(ShellPage::Workspace, cx);
                }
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
            .commands()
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
                line: copy::TAB_UNAVAILABLE_BODY.as_str(),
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

fn provider_state_notice(state: ProviderState) -> Option<::texts::Text> {
    match state {
        ProviderState::Ok => None,
        ProviderState::RateLimited => Some(copy::REVIEW_SYNC_RATE_LIMITED),
        ProviderState::Offline => Some(copy::REVIEW_SYNC_OFFLINE),
    }
}

fn saas_state_notice(state: SaasState) -> Option<::texts::Text> {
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
    states: Vec<::texts::Text>,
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
            messages.push_warning(
                Label::sentence(move || copy::review_sync_notices_missed(missed)),
                cx,
            );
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
