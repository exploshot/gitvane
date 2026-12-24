use crate::molecules::content_layout as layout;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use shared_types::repository_insights::GraphHeatMetric;

use git_engine::{RepositoryWatchImpact, StagePathspecWarning};
use gpui::prelude::*;
use gpui::{
    AnyElement, AnyView, App, AsyncApp, ClickEvent, ClipboardItem, Context, Div, Empty, Entity,
    EventEmitter, FocusHandle, KeyContext, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollEvent, ScrollHandle, SharedString,
    Stateful, StyleRefinement, Subscription, Task, WeakEntity, Window, deferred, div, px, rgb,
};
use gpui_component::input::{MoveDown, MoveUp};
use shared_errors::{Error, Result};
use shared_types::{
    AgentRunId, CommitIdentity, DiffFile, DiffFileSummary, DiffLine, DiffScope, DiffTarget,
    GraphPage, LfsDownloadRequest, LfsPreviewUse, MessageInsights, RefKind, RepositoryStatus,
    RepositoryUnavailableReason, StashEntry, WorkingFileRead, WorkingFileSave, Worktree,
    WorktreeStateRead, WorktreeUnavailableReason,
};
use workspace_runtime::commit_diff::commit_diff_target;
use workspace_runtime::history_reveal::RevealOutcome;
use workspace_runtime::jobs::JobLane;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::repository_watch::RepositoryWatchEvent;
use workspace_runtime::repository_watch_hub::HubSubscription;

use self::history_detail::HistoryDetail;
use self::history_sidebar::HistorySidebar;
use self::modal_focus::ModalFocus;
use self::operations::{push_failure, push_note};
use crate::atoms::{
    ActionHandler, ClickHandler, CodeEditor, FocusRing, IconButtonKind, IconName, IconSize,
    ScrollRegion, SearchInput, SurfaceVariant, TextInput, TooltipExt, adorned_input_field,
    counted_input_field, flow_width_px, icon_button, icon_sized, jump_to_row, keep_top, muted_text,
    press, press_if, reveal_row, scrolled_rows, scrolled_top, secondary_button, split_gutter,
    split_pane_handle, surface, text_action, text_input, toolbar_divider, viewport_rows,
};
use crate::copy;
use crate::element_ids::{
    BACK_TO_PARENT_ID, BRANCH_SWITCHER_ID, CODE_SEARCH_FILES_SCOPE_ID, CODE_SEARCH_SCOPE_ID,
    COMMIT_SEARCH_SCOPE_ID, COMPARE_FILES_ID, COMPARE_NEW_INPUT_ID, COMPARE_OLD_INPUT_ID,
    COMPARE_PATH_INPUT_ID, COMPOSER_AUTHOR_EMAIL_ID, COMPOSER_AUTHOR_NAME_ID,
    COMPOSER_DESCRIPTION_ID, COMPOSER_SUMMARY_ID, DEPENDENCIES_OPEN_ID, DEPENDENCIES_SEARCH_ID,
    DIFF_RESIZE_HANDLE_ID, DISCARD_CONFIRMATION, GRAPH_FIND_ID, HISTORY_ACTIONS_ID,
    HISTORY_COMPARE_FORM_MENU_ID, HISTORY_COMPARE_ID, HISTORY_PURGE_MENU_ID, INSIGHTS_OPEN_ID,
    INSPECTOR_SPLIT_HANDLE_ID, ISSUES_BUTTON_ID, KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_TAB, KEY_UP,
    MANAGEMENT_OVERLAY_ID, MANAGEMENT_OVERLAY_SCROLL_ID, REMOTES_SWITCHER_ID, REPO_PR_OPEN_ID,
    REPO_PR_SEARCH_ID, REPOSITORY_CENTRE_SELECTOR, REPOSITORY_DASHBOARD_ID,
    REPOSITORY_FAILED_SELECTOR, REPOSITORY_OPEN_ID, REPOSITORY_OVERLAY_ID, REPOSITORY_SUBVIEW_ID,
    REPOSITORY_SWITCHER_ID, REPOSITORY_TOOLBAR_SELECTOR, REPOSITORY_UNAVAILABLE_SELECTOR,
    REPOSITORY_VIEW_SELECTOR, REVISION_BROWSER_MENU_ID, SPLIT_HANDLE_ID, STACK_TOGGLE_ID,
    SWITCHER_SEARCH_ID, VIEW_HISTORY_ID, VIEW_MENU_ID, WORKING_DISCARDS_OPEN_ID, WORKING_FILTER_ID,
    WORKING_PANEL_SELECTOR, compare_file_id, hunk_discard_id, hunk_stage_id, hunk_unstage_id,
    is_destructive_dialog_cancel_key, view_menu_item_id,
};
use crate::instrumentation::{
    REPOSITORY_APPLY_LOAD_EVENT, REPOSITORY_FIRST_RENDER_EVENT, REPOSITORY_LOAD_SUBMITTED_EVENT,
    REPOSITORY_PAGE_RESULT_EVENT, REPOSITORY_PREVIEW_APPLIED_EVENT, REPOSITORY_REFS_LOADED_EVENT,
    RepositoryOpenProbe,
};
use crate::jobs::{
    BackgroundJobs, JobCanceller, JobOutcome, SUPERSEDED_RETRY_LIMIT, is_cancelled,
    is_live_duplicate, is_scheduler_shutdown, is_superseded, track, track_cancellable, track_read,
};
use crate::messages::{
    MessageCentre, MessageKey, MessageKind, MessageSeverity, deliver_from_task,
    report_syntax_failures,
};
use crate::model::times::{epoch_seconds, relative_bucket};
use crate::model::{
    BRANCH_CONTAINS_DEBOUNCE, BranchReviewModel, ChangeCounts, CheckEffect, CodeSearchEffect,
    CodeSearchModel, CommandAction, CommandPalette, CommandsModel, CommitCard, CommitDrafts,
    CommitHeader, CommitMoment, CommitSelection, CompareField, CompareFiles, CompareForm,
    ComposerField, ComposerModel, ComposerRefusal, ConflictsModel, ContainsFilter, ContextAction,
    ContextIntent, ContextLoad, DependencyConfigDialog, DependencyInsightsModel, DetailEffect,
    DetailModel, DiffEffect, DiffLayout, DiffMode, DiffModel, DiffPane, DiffStatus, DiscardTarget,
    DivergenceKey, FileLocation, FileState, FindScope, FindState, GraphColumn, GraphColumns,
    GraphHover, GraphInsights, GraphModel, GraphRefAction, GraphRefView, GraphStatus,
    HistoryPurgeModel, HistoryReorder, HunkAction as HunkKind, InsightsModel, IssuePill,
    IssuesModel, LfsDownloadTarget, LineAnchor, Listing, LoadEffect, LoadGate, LocalReviewAction,
    LocalReviewModel, LocalReviewTab, ManagementAction, ManagementModel, ManagementTab, MenuAction,
    MenuChoice, MenuHighlight, OperationAction, OperationsModel, OutboxList, OwnershipGapsModel,
    PRIMARY_FIELD, PageEffect, PageRequest, PaletteStep, PictureId, PullRequestKey,
    PullRequestKeys, PurgeAction, RangeSummary, RebaseDraft, RefRowKind, RefRowView, RefSection,
    RefSectionKind, ReleaseModel, RemoteHostState, RepositoryData, RepositoryPullRequestsModel,
    RepositorySettingsAction, RepositorySettingsModel, RepositorySettingsTab, RepositoryShortcut,
    RepositorySubview, RepositorySurface, RepositorySurfaces, ReviewPanes, ReviewTarget, RowView,
    RunDraft, SECTION_COUNT, SavedRow, SectionStates, SelectionChecks, SelectionGesture,
    SourceEditModel, SourceEffect, SourcePhase, SplitDrag, SplitLayout, SplitSide, StackModel,
    StackPlanModel, StashCommand, StashDropStep, StashPart, StashPreview, SwitchDialogState,
    SwitcherMenu, TaskBase, ToolbarAction, ToolbarMenu, ToolbarReadiness, WatchStartEffect,
    WorkingEffect, WorkingGroup, WorkingMutation, WorkingStatus, WorkingTreeModel, WorktreeFailure,
    WorktreeHealth, WorktreeReadout, WorktreeRowView, commit_prefix, contains_revision,
    current_worktree, message_notices, next_hit, reorder_block, row_scroll_offset_px,
    saved_view_id, short_oid, sidebar_sections, stash_label, unavailable_line, watch_start_effect,
    with_saved_views, with_worktree_readouts, worktree_rows, worktree_status_targets,
    worktree_unavailable_line,
};
use crate::model::{
    ComposerAction, Revised, Unavailable, diff_read, discard_capture, discard_summary,
    save_required_mutation,
};
use crate::model::{GRAPH_HEAT_REQUEST_DELAY, GraphHeat, HeatRequest};
use crate::model::{SidebarEdit, SidebarFocus, SidebarLayout};
use crate::molecules::{
    BranchNameDraft, CentreTabView, ColumnGesture, ColumnGestureHandler, ContextRequest,
    DismissHandler, DropdownAlign, FindBarHandlers, FindKey, FocusTrap, GapAction,
    InsightsToggleAction, OverflowItem, OverflowMenu, Segment, Switcher, SwitcherChoice,
    SwitcherPanel, TicketLinks, centre_bar, centre_tab, choice_row, dropdown_host, find_bar,
    find_key, hunk_actions, menu_row, mode_pill, overflow_menu, segmented_control, switcher_button,
    switcher_dropdown, switcher_item_id, tab_track, windowed_file_selector,
};
use crate::organisms::{
    AgentMarkers, AuthorFields, BinPick, BlameTools, CardHover, CloseAction, CodeSearchOpen,
    CodeSearchReveal, CommandHandler, CommandPanelState, CommitAction, CommitComposer, CommitFocus,
    CommitGraph, CommitGraphHandlers, CommitReorder, CommitSelect, CompareRun, ComposerHandlers,
    ConflictScrolls, ContextHost, DependencyLens, DetailIntent, DiffTools, DiffViewer, FileText,
    FocusAction, GraphInsightsProps, HunkAction, HunkStepAction, InsightsClear, LayoutAction,
    LfsDownloadAction, LineAction, MenuHandler, ModeAction, RecoveryHandlers, RecoveryNotice,
    RefAct, SourceActions, SourceEditor, StashPage, ToolbarHandler, ToolbarHandlers, ToolbarState,
    UncommittedSelect, WorkingActions, WorkingGroupAction, WorkingRowAction, WorkingRowContext,
    WorkingRowHover, WorkingTree, WorktreeOpen, code_search_panel, commit_composer, commit_graph,
    commit_rows_scope, compare_form_panel, consequence_confirmation, diff_viewer, modal_frame,
    repository_loading_body, repository_recovery, repository_toolbar_actions, revert_hunk_action,
    source_editor, stash_page, step_hunk, working_tree,
};
use crate::runtime::{
    DeferredListings, RepositoryRuntime, RuntimeFuture, SavedGraphView, StatusRequest,
    WatchBaseline, both_started,
};
use crate::shortcuts::{
    REPOSITORY_CONTEXT, ShortcutRegistry, TAB_OWNER_CONTEXT, TEXT_FIELD_CONTEXT,
};
use crate::theme;
use crate::views::BlameHost;
use crate::views::diff_images::{load_diff_images, load_diff_uassets};
use crate::views::scoped_view::ScopedView;
use gpui_base::v_flex;
use worktree_inspection::{InspectedWorktree, WatchSignal, WorkingTarget};

const REVEAL_RETRY_LIMIT: u32 = 3;
const WORKTREE_STATUS_BATCH_PATHS: usize = 32;
const TAGS_MESSAGE_GROUP: &str = "repository-tags";
const WORKTREES_MESSAGE_GROUP: &str = "repository-worktrees";
const LEASES_MESSAGE_GROUP: &str = "repository-leases";
const SUBMODULES_MESSAGE_GROUP: &str = "repository-submodules";
const SUBTREES_MESSAGE_GROUP: &str = "repository-subtrees";
const COMPARE_MESSAGE_GROUP: &str = "repository-compare";
const COMPARE_OLD_REF_PICKER: &str = "compare-old-ref-picker";
const COMPARE_NEW_REF_PICKER: &str = "compare-new-ref-picker";
const COMPARE_TAG_REF_PREFIX: &str = "refs/tags/";
const REPOSITORY_UNAVAILABLE_GROUP: &str = "repository-unavailable";
const WORKING_STATS_GROUP_SUFFIX: &str = ":working-stats";
const SECONDS_PER_MINUTE: i32 = 60;

#[macro_use]
mod forward;
mod amend_notices;
mod code_index;
mod commands;
mod commit_card;
mod context_menu;
use context_menu::ContextReturn;
mod branch_review;
mod coupling;
mod dependencies;
mod dependency_tab;
mod diff_pane;
mod discard;
mod discards_modal;
mod file_blame;
mod history_detail;
mod history_purge;
mod history_sidebar;
mod host;
mod insights;
mod integrations;
mod issue_pill;
mod issues;
mod local_review;
mod management;
mod modal_focus;
mod operations;
mod ownership;
mod pin;
mod pull_request_preview;
mod pull_requests;
mod ref_menu;
mod rejected_push;
mod release;
mod revision_browser;
mod searches;
mod settings;
mod sidebar;
mod sidebar_layout;
mod stack;
mod stack_plan;
mod submodule_modal;
mod switch_dialog;
mod tracked;
mod triage;
mod undo;
mod worktrees_modal;
use tracked::LoadKind;
mod workers;
mod worktree_inspection;
mod write_queue;

pub(super) use self::write_queue::WriteQueue;
use amend_notices::{MESSAGE_INSIGHTS_NOTICE_GROUP, NoticedComposer};
use gpui_component::scroll::Scrollable;

struct BaseSections {
    revision: u64,
    clock: i64,
    query: String,
    sections: Vec<RefSection>,
}

enum RepositoryState {
    Loading,
    Remote,
    Ready(Box<RepositoryData>),
    Unavailable(RepositoryUnavailableReason),
    Failed(String),
}

pub struct RepositoryHeader {
    pub label: SharedString,
    pub location: Option<String>,
    pub recents: Vec<RowView>,
}

pub enum RepositoryEvent {
    Closed,
    Open(PathBuf),
    OpenSubmodule(PathBuf),
    OpenRecent(String),
    PickRepository,
    RemoveRecent(String),
    AccountsChanged,
    OpenDependencySettings,
    OpenAccountSettings,
    PrepareAgentFlow(RunDraft),
    OpenReview(ReviewTarget),
    OpenAgentRun(AgentRunId),
    RunAgentOnWorktree(TaskBase),
    OpenSavedPullRequestView(String),
    WorkingTreeChanged,
}

struct ScrollAnchor {
    sha: String,
    row: usize,
}

struct HistoryScopes {
    rows: Entity<ScopedView<RepositoryView>>,
    sidebar: Option<Entity<HistorySidebar>>,
    detail: Option<Entity<HistoryDetail>>,
    working: Entity<ScopedView<RepositoryView>>,
    diff: Entity<ScopedView<RepositoryView>>,
    issues: Entity<ScopedView<RepositoryView>>,
    pull_requests: Entity<ScopedView<RepositoryView>>,
    pull_request_detail: Entity<ScopedView<RepositoryView>>,
    dependencies: Entity<ScopedView<RepositoryView>>,
}

impl HistoryScopes {
    fn new(
        parent: &Entity<RepositoryView>,
        messages: &Entity<MessageCentre>,
        cx: &mut Context<RepositoryView>,
    ) -> Self {
        Self {
            rows: ScopedView::new(parent, messages, RepositoryView::history_rows, cx),
            sidebar: None,
            detail: None,
            working: ScopedView::new(parent, messages, RepositoryView::working_pane, cx),
            diff: ScopedView::new(parent, messages, RepositoryView::diff_scope, cx),
            issues: ScopedView::probed(
                parent,
                messages,
                RepositoryView::issues_scope,
                RepositoryView::issues_inputs,
                cx,
            ),
            pull_requests: ScopedView::new(
                parent,
                messages,
                RepositoryView::pull_requests_scope,
                cx,
            ),
            pull_request_detail: ScopedView::new(
                parent,
                messages,
                RepositoryView::pull_request_detail_scope,
                cx,
            ),
            dependencies: ScopedView::probed(
                parent,
                messages,
                RepositoryView::dependencies_scope,
                RepositoryView::dependencies_inputs,
                cx,
            ),
        }
    }
}

#[derive(PartialEq)]
struct IssuesInputs {
    revisions: [u64; 2],
    card: (Option<String>, Point<Pixels>),
    data_revision: u64,
    subview: RepositorySubview,
    scroll: [u32; 2],
    clock: i64,
}

#[derive(PartialEq)]
struct DependenciesInputs {
    revision: u64,
    subview: RepositorySubview,
    scroll: [u32; 2],
    clock: i64,
}

#[derive(Default)]
pub(super) struct OpenRepositories(HashMap<PathBuf, gpui::WeakEntity<RepositoryView>>);

impl gpui::Global for OpenRepositories {}

pub struct RepositoryView {
    history_scopes: HistoryScopes,
    scroll_anchor: Option<ScrollAnchor>,
    runtime: RepositoryRuntime,
    path: PathBuf,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    state: RepositoryState,
    data_revision: u64,
    base_sections: RefCell<Option<BaseSections>>,
    loads: LoadGate,
    lease_loads: LoadGate,
    insight_loads: LoadGate,
    history_reorder: HistoryReorder,
    reorder_loads: LoadGate,
    reorder_due: bool,
    open_deferred: bool,
    open_preview: Option<shared_types::RepositoryOpenSummary>,
    open_summary_sent: Option<shared_types::RepositoryOpenSummary>,
    open_summary_save: Rc<RefCell<WriteQueue<shared_types::RepositoryOpenSummary>>>,
    head_follow: Option<String>,
    history_worktrees: Listing<Vec<Worktree>>,
    reload_everything: bool,
    working_unread: bool,
    open_probe: RepositoryOpenProbe,
    divergence_loads: LoadGate,
    divergence_requested: Vec<DivergenceKey<String>>,
    selection_checks: SelectionChecks,
    filter: String,
    selected: Option<String>,
    shown_stash: Option<StashPreview>,
    graph: GraphModel,
    graph_scroll: ScrollHandle,
    graph_viewport_px: f32,
    reveal_generation: u64,
    reveal_retries: u32,
    abandoned_reloads: u32,
    revealing: Option<String>,
    history_job: Rc<Cell<Option<u64>>>,
    find: FindState,
    graph_insights: GraphInsights,
    graph_heat: GraphHeat,
    files_focus: FocusHandle,
    graph_selected: Option<String>,
    graph_members: CommitSelection,
    graph_columns: GraphColumns,
    code_search: CodeSearchModel,
    code_indexing: code_index::CodeIndexing,
    code_index_cancel: code_index::IndexCancel,
    branch_contains: ContainsFilter,
    branch_contains_debounce: Option<Task<()>>,
    file_search_debounce: Option<Task<()>>,
    file_hits_scroll: ScrollHandle,
    repo_pr_search_debounce: Option<Task<()>>,
    pr_selection_settle: Option<Task<()>>,
    issue_selection_settle: Option<Task<()>>,
    reported_pr_search_refusal: Option<String>,
    compare_form: CompareForm,
    compare_ref_menu: Option<CompareField>,
    shown_compare: Option<ShownCompare>,
    compare_file: Option<usize>,
    compare_files: CompareFiles,
    card: CommitCard,
    issue_card: CommitCard,
    pill_card: CommitCard,
    branch_card: CommitCard,
    issue_pill: IssuePill,
    dependency_card: CommitCard,
    blame_card: CommitCard,
    stack_pr_card: CommitCard,
    rows_focus: FocusHandle,
    graph_menu: Option<String>,
    graph_menu_highlight: MenuHighlight,
    graph_hover: Option<GraphHover>,
    graph_hover_epoch: u64,
    graph_hover_target: Option<String>,
    subview: RepositorySubview,
    history_menu_open: bool,
    views_menu_open: bool,
    context: ContextHost,
    toolbar_menu: Option<ToolbarMenu>,
    switcher_menu: Option<SwitcherMenu>,
    switcher_search: CommandPalette,
    searches: HashMap<&'static str, SearchInput>,
    search_focus_pending: Option<&'static str>,
    ref_mutations: u32,
    toolbar_focus: FocusRing,
    repository_label: SharedString,
    parent: Option<(PathBuf, SharedString)>,
    recents: Vec<RowView>,
    root_focus: FocusHandle,
    surface_was_open: bool,
    branch_blur: Option<Subscription>,
    context_return: ContextReturn,
    diff: DiffModel,
    review_diff: DiffModel,
    diff_scroll: ScrollHandle,
    compare_files_scroll: ScrollHandle,
    detail: Rc<DetailModel>,
    detail_scroll: ScrollHandle,
    inspection_scroll: ScrollHandle,
    conflict_scrolls: ConflictScrolls,
    conflicts_focus: FocusHandle,
    conflicts_leave: ModalFocus,
    working: WorkingTreeModel,
    inspected: Option<InspectedWorktree>,
    inspected_working: WorkingTreeModel,
    worktree_counts: BTreeMap<String, WorktreeReadout>,
    worktree_health: WorktreeHealth,
    flights: BTreeMap<LoadKind, (u64, Task<()>)>,
    background_loads: BTreeMap<u64, Task<()>>,
    pending: BTreeSet<LoadKind>,
    watch_settled: bool,
    worktree_queue: VecDeque<String>,
    coupling_paths: Vec<String>,
    ownership: OwnershipGapsModel,
    ownership_subscription: Option<crate::runtime::index_ready::IndexSubscription>,
    noticed: NoticedComposer,
    commit_prefix: Option<String>,
    working_scrolls: [ScrollHandle; SECTION_COUNT],
    working_side: Option<WorkingGroup>,
    status_request: StatusRequest,
    pending_file: Option<SharedString>,
    pending_discard: Option<DiscardTarget>,
    discard_prompt: Option<crate::model::DiscardSaveRequired>,
    discard_prompt_modal: modal_focus::ModalFocus,
    composer: ComposerModel,
    source: SourceEditModel,
    file_gate: LoadGate,
    file_content: FileState,
    source_editor: Option<CodeEditor>,
    drafts: Rc<RefCell<CommitDrafts>>,
    discard_focus: FocusHandle,
    composer_focus: Option<ComposerField>,
    rebase_modal: modal_focus::ModalFocus,
    identity: Option<CommitIdentity>,
    remote_host: Option<String>,
    host: RemoteHostState,
    sidebar: SplitLayout,
    sidebar_scroll: ScrollHandle,
    sidebar_focus: SidebarFocus,
    sidebar_focus_handle: FocusHandle,
    stack_focus_handle: FocusHandle,
    stack_badge_focus: FocusRing,
    section_states: SectionStates,
    collapsed_folders: HashSet<String>,
    confirming_stash: Option<String>,
    inspector: SplitLayout,
    pull_request_detail: SplitLayout,
    review_panes: ReviewPanes,
    diff_height: f32,
    diff_height_saved: f32,
    sidebar_width_saved: f32,
    inspector_width_saved: f32,
    diff_pane_touched: bool,
    diff_pane_save: Rc<RefCell<WriteQueue<shared_types::RepositoryPaneLayout>>>,
    pin_save: Rc<RefCell<WriteQueue<Option<String>>>>,
    sidebar_layout: SidebarLayout,
    sidebar_layout_pending: Option<Vec<SidebarEdit>>,
    sidebar_layout_save: Rc<RefCell<WriteQueue<SidebarLayout>>>,
    filter_save: Rc<RefCell<WriteQueue<Option<shared_types::GraphSeedFilter>>>>,
    diff_focus: FocusHandle,
    diff_close_focus: FocusHandle,
    diff_pane: DiffPane,
    drag: Option<SplitDrag>,
    commands: CommandsModel,
    operations: OperationsModel,
    undo: crate::model::UndoModel,
    undo_modal: modal_focus::ModalFocus,
    management: ManagementModel,
    insights: InsightsModel,
    insights_subscription: Option<crate::runtime::index_ready::IndexSubscription>,
    dependencies: [Revised<DependencyInsightsModel>; 2],
    dependency_refresh_subscribed: bool,
    dependency_policy_focus: FocusRing,
    dependency_scroll: ScrollHandle,
    dependency_config: Option<DependencyConfigDialog>,
    dependency_config_generation: u64,
    dependency_config_focus: FocusHandle,
    dependency_config_focus_pending: bool,
    dependency_table_focus: FocusHandle,
    switch_dialog: Option<SwitchDialogState>,
    switch_dialog_focus: FocusHandle,
    switch_dialog_focus_pending: bool,
    history_purge: HistoryPurgeModel,
    release: ReleaseModel,
    branch_review: BranchReviewModel,
    stack: StackModel,
    stack_plan: StackPlanModel,
    pub issues: Revised<IssuesModel>,
    triage: Revised<triage::Triage>,
    issues_list_focus: FocusHandle,
    issues_scroll: ScrollHandle,
    issue_detail_scroll: ScrollHandle,
    issues_activation: Option<Subscription>,
    pull_requests_scroll: ScrollHandle,
    pr_suggestions_scroll: ScrollHandle,
    saved_views: Vec<SavedRow>,
    settings: RepositorySettingsModel,
    integrations: integrations::IntegrationsState,
    repository_pull_requests: RepositoryPullRequestsModel,
    preview_pages: pull_request_preview::PreviewPages,
    preview_form_focus: FocusHandle,
    outbox: OutboxList,
    local_review: LocalReviewModel,
    pull_requests_focus: FocusHandle,
    list_keys: PullRequestKeys,
    working_keys: PullRequestKeys,
    management_focus: FocusHandle,
    worktrees_modal: worktrees_modal::WorktreesModalState,
    discards_modal: discards_modal::DiscardsModalState,
    submodule_modal: modal_focus::ModalFocus,
    rejected_push: rejected_push::RejectedPushState,
    revision_browser: revision_browser::RevisionBrowserState,
    workers: workers::WorkersState,
    account_emails_failure_reported: bool,
    _watching: Task<()>,
}

impl EventEmitter<RepositoryEvent> for RepositoryView {}

impl Drop for RepositoryView {
    fn drop(&mut self) {
        self.drafts.borrow_mut().keep(self.path.clone(), &self.composer);
        self.close_inspection();
    }
}

impl RepositoryView {
    pub fn new(
        runtime: RepositoryRuntime,
        path: PathBuf,
        header: RepositoryHeader,
        messages: Entity<MessageCentre>,
        jobs: Entity<BackgroundJobs>,
        drafts: Rc<RefCell<CommitDrafts>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let remote = workers::remote_endpoint(&path).is_some();
        let followed = messages.clone();
        let mut composer = ComposerModel::default();
        if let Some(draft) = drafts.borrow_mut().take(&path) {
            composer = draft;
        }
        let mut view = Self {
            history_scopes: HistoryScopes::new(&cx.entity(), &messages, cx),
            runtime,
            path,
            messages,
            jobs,
            state: if remote { RepositoryState::Remote } else { RepositoryState::Loading },
            data_revision: 0,
            base_sections: RefCell::new(None),
            loads: LoadGate::default(),
            lease_loads: LoadGate::default(),
            insight_loads: LoadGate::default(),
            history_reorder: HistoryReorder::default(),
            reorder_loads: LoadGate::default(),
            reorder_due: false,
            open_deferred: true,
            open_preview: None,
            open_summary_sent: None,
            open_summary_save: Rc::default(),
            head_follow: None,
            history_worktrees: Listing::Pending,
            reload_everything: false,
            working_unread: false,
            open_probe: RepositoryOpenProbe::start(),
            divergence_loads: LoadGate::default(),
            divergence_requested: Vec::new(),
            selection_checks: SelectionChecks::default(),
            filter: String::new(),
            selected: None,
            shown_stash: None,
            graph: GraphModel::default(),
            graph_scroll: ScrollHandle::new(),
            graph_viewport_px: 0.0,
            reveal_generation: 0,
            reveal_retries: 0,
            abandoned_reloads: 0,
            revealing: None,
            history_job: Rc::default(),
            scroll_anchor: None,
            find: FindState::default(),
            graph_insights: GraphInsights::default(),
            graph_heat: GraphHeat::default(),
            files_focus: cx.focus_handle(),
            graph_selected: None,
            graph_members: CommitSelection::default(),
            graph_columns: GraphColumns::default(),
            code_search: CodeSearchModel::default(),
            code_indexing: code_index::CodeIndexing::default(),
            code_index_cancel: code_index::IndexCancel::default(),
            branch_contains: ContainsFilter::default(),
            branch_contains_debounce: None,
            file_search_debounce: None,
            file_hits_scroll: ScrollHandle::new(),
            repo_pr_search_debounce: None,
            pr_selection_settle: None,
            issue_selection_settle: None,
            reported_pr_search_refusal: None,
            compare_form: CompareForm::default(),
            compare_ref_menu: None,
            shown_compare: None,
            compare_file: None,
            compare_files: CompareFiles::default(),
            card: CommitCard::default(),
            issue_card: CommitCard::default(),
            pill_card: CommitCard::default(),
            branch_card: CommitCard::default(),
            issue_pill: IssuePill::default(),
            dependency_card: CommitCard::default(),
            blame_card: CommitCard::default(),
            stack_pr_card: CommitCard::default(),
            rows_focus: cx.focus_handle(),
            graph_menu: None,
            graph_menu_highlight: MenuHighlight::default(),
            graph_hover: None,
            graph_hover_epoch: 0,
            graph_hover_target: None,
            subview: RepositorySubview::default(),
            history_menu_open: false,
            views_menu_open: false,
            context: ContextHost::new(cx.focus_handle()),
            toolbar_menu: None,
            switcher_menu: None,
            switcher_search: CommandPalette::default(),
            searches: HashMap::new(),
            search_focus_pending: None,
            ref_mutations: 0,
            toolbar_focus: FocusRing::default(),
            repository_label: header.label,
            parent: None,
            recents: header.recents,
            root_focus: cx.focus_handle(),
            surface_was_open: false,
            branch_blur: None,
            context_return: ContextReturn::default(),
            diff: DiffModel::default(),
            review_diff: DiffModel::default(),
            diff_scroll: ScrollHandle::new(),
            compare_files_scroll: ScrollHandle::new(),
            detail: Rc::default(),
            detail_scroll: ScrollHandle::new(),
            inspection_scroll: ScrollHandle::new(),
            conflict_scrolls: ConflictScrolls::default(),
            conflicts_focus: cx.focus_handle(),
            conflicts_leave: ModalFocus::new(cx),
            working: WorkingTreeModel::default(),
            inspected: None,
            inspected_working: WorkingTreeModel::default(),
            worktree_counts: BTreeMap::new(),
            worktree_health: WorktreeHealth::default(),
            flights: BTreeMap::new(),
            background_loads: BTreeMap::new(),
            pending: BTreeSet::new(),
            watch_settled: remote,
            worktree_queue: VecDeque::new(),
            coupling_paths: Vec::new(),
            ownership: OwnershipGapsModel::default(),
            ownership_subscription: None,
            noticed: NoticedComposer::QUIET,
            commit_prefix: None,
            working_scrolls: std::array::from_fn(|_| ScrollHandle::new()),
            working_side: None,
            status_request: StatusRequest::Passive,
            pending_file: None,
            pending_discard: None,
            discard_prompt: None,
            discard_prompt_modal: modal_focus::ModalFocus::new(cx),
            composer,
            source: SourceEditModel::default(),
            file_gate: LoadGate::default(),
            file_content: FileState::default(),
            source_editor: None,
            drafts,
            discard_focus: cx.focus_handle(),
            composer_focus: None,
            rebase_modal: modal_focus::ModalFocus::new(cx),
            identity: None,
            remote_host: header.location,
            host: RemoteHostState::NoSession,
            sidebar: SplitLayout::new(SplitSide::Sidebar),
            sidebar_scroll: ScrollHandle::new(),
            sidebar_focus: SidebarFocus::default(),
            sidebar_focus_handle: cx.focus_handle().tab_stop(true),
            stack_focus_handle: cx.focus_handle().tab_stop(true),
            stack_badge_focus: FocusRing::default(),
            section_states: SectionStates::new(),
            collapsed_folders: HashSet::new(),
            confirming_stash: None,
            inspector: SplitLayout::new(SplitSide::Inspector),
            pull_request_detail: SplitLayout::new(SplitSide::PullRequest),
            review_panes: ReviewPanes::default(),
            diff_height: theme::DIFF_DEFAULT_HEIGHT_PX,
            diff_height_saved: theme::DIFF_DEFAULT_HEIGHT_PX,
            sidebar_width_saved: theme::PANE_NAV_DEFAULT_PX,
            inspector_width_saved: theme::PANE_ASIDE_DEFAULT_PX,
            diff_pane_touched: false,
            diff_pane_save: Rc::default(),
            pin_save: Rc::default(),
            sidebar_layout: SidebarLayout::default(),
            sidebar_layout_pending: Some(Vec::new()),
            sidebar_layout_save: Rc::default(),
            filter_save: Rc::default(),
            diff_focus: cx.focus_handle(),
            diff_close_focus: cx.focus_handle().tab_stop(true),
            diff_pane: DiffPane::default(),
            drag: None,
            commands: CommandsModel::default(),
            operations: OperationsModel::default(),
            undo: crate::model::UndoModel::default(),
            undo_modal: modal_focus::ModalFocus::new(cx),
            management: ManagementModel::default(),
            insights: InsightsModel::default(),
            insights_subscription: None,
            dependencies: Default::default(),
            dependency_refresh_subscribed: false,
            dependency_policy_focus: FocusRing::default(),
            dependency_scroll: ScrollHandle::new(),
            dependency_config: None,
            dependency_config_generation: 0,
            dependency_config_focus: cx.focus_handle(),
            dependency_config_focus_pending: false,
            dependency_table_focus: cx.focus_handle(),
            switch_dialog: None,
            switch_dialog_focus: cx.focus_handle(),
            switch_dialog_focus_pending: false,
            history_purge: HistoryPurgeModel::default(),
            release: ReleaseModel::default(),
            branch_review: BranchReviewModel::default(),
            stack: StackModel::default(),
            stack_plan: StackPlanModel::default(),
            issues: Revised::default(),
            triage: Revised::default(),
            issues_list_focus: cx.focus_handle(),
            issues_scroll: ScrollHandle::new(),
            issue_detail_scroll: ScrollHandle::new(),
            issues_activation: None,
            pull_requests_scroll: ScrollHandle::new(),
            pr_suggestions_scroll: ScrollHandle::new(),
            saved_views: Vec::new(),
            settings: RepositorySettingsModel::default(),
            integrations: integrations::IntegrationsState::new(cx),
            repository_pull_requests: RepositoryPullRequestsModel::default(),
            preview_pages: pull_request_preview::PreviewPages::default(),
            preview_form_focus: cx.focus_handle(),
            outbox: OutboxList::default(),
            local_review: LocalReviewModel::default(),
            pull_requests_focus: cx.focus_handle(),
            list_keys: PullRequestKeys::default(),
            working_keys: PullRequestKeys::default(),
            management_focus: cx.focus_handle(),
            worktrees_modal: worktrees_modal::WorktreesModalState::new(cx),
            discards_modal: discards_modal::DiscardsModalState::new(cx),
            submodule_modal: modal_focus::ModalFocus::new(cx),
            rejected_push: rejected_push::RejectedPushState::new(cx),
            revision_browser: revision_browser::RevisionBrowserState::new(cx),
            workers: workers::WorkersState::new(),
            account_emails_failure_reported: false,
            _watching: Task::ready(()),
        };
        cx.observe(&cx.entity(), |this, _, cx| {
            this.push_history_sidebar(cx);
            this.push_history_detail(cx);
        })
        .detach();
        view.dismiss_notices_on_release(cx);
        view.finish_operation_job_on_release(cx);
        Self::stop_previews_on_release(cx);
        view.stop_code_index_on_release(cx);
        view.load_undo_steps(cx);
        view.load_workers(cx);
        view.load_host(cx);
        view.restore_pane_layout(cx);
        view.restore_sidebar_layout(cx);
        let saved = view.runtime.graph_view(view.path.clone());
        let watching = (!remote).then(|| {
            (view.runtime.watch_baseline(view.path.clone()), view.runtime.watch(view.path.clone()))
        });
        view._watching = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            open_and_follow(&this, &followed, saved, watching, cx).await;
        });
        view
    }

    pub fn set_recents(&mut self, recents: Vec<RowView>, cx: &mut Context<Self>) {
        if self.recents != recents {
            self.recents = recents;
            cx.notify();
        }
    }

    pub(super) fn shows_path(&self) -> bool {
        self.remote_host.is_none()
            && !self.path.to_str().is_some_and(shared_types::endpoint::is_remote_endpoint)
    }

    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.open_deferred && matches!(self.state, RepositoryState::Ready(_)) {
            self.refresh_working(cx);
        }
        self.reload_everything = true;
        self.working_unread = false;
        self.start_reload(cx);
    }

    fn start_reload(&mut self, cx: &mut Context<Self>) {
        self.load_undo_steps(cx);
        if self.coalesced(LoadKind::Repository) {
            return;
        }
        let generation = self.loads.begin();
        self.open_probe.mark(REPOSITORY_LOAD_SUBMITTED_EVENT);
        let loading = self.runtime.load(self.path.clone(), self.open_probe.clock());
        self.spawn_single_flight(
            LoadKind::Repository,
            copy::JOB_LOADING_REPOSITORY,
            loading,
            cx,
            move |view, outcome, cx| view.apply_load(generation, outcome, cx),
        );
    }

    fn load_divergence(&mut self, cx: &mut Context<Self>) {
        let pending = match &self.state {
            RepositoryState::Ready(data) => data.pending_divergence(),
            _ => Vec::new(),
        };
        if pending == self.divergence_requested {
            return;
        }
        let generation = self.divergence_loads.begin();
        self.divergence_requested = pending;
        if self.divergence_requested.is_empty() {
            return;
        }
        let counting = self.runtime.branch_divergence(self.path.clone());
        self.spawn_single_flight(
            LoadKind::Divergence,
            copy::JOB_COUNTING_DIVERGENCE,
            counting,
            cx,
            move |view, outcome, cx| {
                if !view.divergence_loads.admits(generation) {
                    return;
                }
                match outcome {
                    Ok(counted) => {
                        view.data_revision += 1;
                        if let RepositoryState::Ready(data) = &mut view.state {
                            data.adopt_divergence(&counted, &HashSet::new());
                            view.graph.set_refs(&data.branches, &data.uncounted, data.trunk());
                            if let Listing::Listed(worktrees) = &data.worktrees {
                                view.graph.set_worktrees(&view.path, worktrees);
                            }
                        }
                        view.load_divergence(cx);
                    }
                    Err(error) => {
                        view.divergence_requested.clear();
                        if !is_superseded(&error) {
                            view.report_read_error(copy::DIVERGENCE_LOAD_FAILED, &error, cx)
                        }
                    }
                }
            },
        );
    }

    fn apply_load(
        &mut self,
        generation: u64,
        outcome: Result<RepositoryData>,
        cx: &mut Context<Self>,
    ) {
        self.open_probe.mark(REPOSITORY_APPLY_LOAD_EVENT);
        let toolbar_height = self.first_visible_anchor().map(|_| self.operation_toolbar_height());
        self.data_revision += 1;
        self.state = match self.loads.resolve(generation, outcome) {
            LoadEffect::Stale => return,
            LoadEffect::Ready(mut data) => {
                let weak = cx.entity().downgrade();
                if cx
                    .try_global::<OpenRepositories>()
                    .is_none_or(|open| open.0.get(&self.path) != Some(&weak))
                {
                    let open = &mut cx.default_global::<OpenRepositories>().0;
                    open.retain(|_, view| view.upgrade().is_some());
                    open.insert(self.path.clone(), weak);
                }
                let opening = !matches!(self.state, RepositoryState::Ready(_));
                let group = self.notice_group(REPOSITORY_UNAVAILABLE_GROUP);
                self.messages.update(cx, |messages, cx| messages.dismiss_group(&group, cx));
                let everything = std::mem::take(&mut self.reload_everything) || opening;
                let unread = self.working_unread;
                self.working_unread &= self.pending.contains(&LoadKind::Repository);
                let mut head_moved = false;
                if let RepositoryState::Ready(previous) = &self.state {
                    head_moved = data.moves_head(previous);
                    data.keep_listings(previous);
                    data.adopt_divergence(&previous.branches, &previous.uncounted);
                }
                self.sync_shown_stash(&data, cx);
                self.management.set_remotes(data.remotes.clone());
                self.management.set_subtrees(data.subtrees.clone());
                if self.management.tab() == Some(ManagementTab::Worktrees) {
                    self.load_management(ManagementTab::Worktrees, cx);
                }
                if self.subview == RepositorySubview::Stacks {
                    let wanted = self.stack.wanted_stack_id();
                    self.load_stacks(wanted, cx);
                }
                if !self.open_deferred {
                    if opening || (unread && head_moved) {
                        self.refresh_working(cx);
                    }
                    if everything {
                        self.load_deferred_open(cx);
                    } else if head_moved {
                        self.load_identity(cx);
                        self.load_commit_prefix(cx);
                    }
                    if everything || head_moved {
                        self.load_subtrees(cx);
                    }
                    self.load_listings(cx);
                    self.refresh_code_index(cx);
                }
                if head_moved && self.code_search.scope() == FindScope::Files {
                    self.stop_file_search(cx);
                    self.code_search.clear();
                    self.run_file_search(true, cx);
                }
                let pin = self.graph.set_refs(&data.branches, &data.uncounted, data.trunk());
                if let Some((generation, revision)) = self.branch_contains.refresh() {
                    self.scan_branch_contains(generation, revision, cx);
                }
                if pin.cleared {
                    self.persist_pin(None, cx);
                }
                if pin.filter_dropped {
                    self.persist_seed_filter(cx);
                }
                self.graph_menu_highlight = MenuHighlight::default();
                if self.branch_card.open().is_some() && self.branch_card_view().is_none() {
                    self.branch_card.dismiss();
                }
                if let Listing::Listed(worktrees) = &data.worktrees {
                    self.graph.set_worktrees(&self.path, worktrees);
                }
                if pin.moved || pin.filter_dropped || self.reloads_graph(&data) {
                    self.reload_history(cx);
                } else if self.selection_checks.take_deferred() {
                    self.check_selection(cx);
                }
                self.reorder_due = !self.open_deferred;
                self.open_probe.mark(REPOSITORY_REFS_LOADED_EVENT);
                if opening {
                    cx.emit(RepositoryEvent::WorkingTreeChanged);
                }
                RepositoryState::Ready(data)
            }
            LoadEffect::Unavailable(reason) => {
                if reason == RepositoryUnavailableReason::PermissionDenied {
                    self.push_repository_unavailable(reason, cx);
                }
                self.mark_unavailable(reason, cx);
                self.sync_operation_job(cx);
                cx.notify();
                return;
            }
            LoadEffect::Unreadable(detail) => {
                push_note(&self.messages, copy::REPOSITORY_UNAVAILABLE, Some(detail), cx);
                self.mark_unavailable(RepositoryUnavailableReason::PermissionDenied, cx);
                self.sync_operation_job(cx);
                cx.notify();
                return;
            }
            LoadEffect::EndpointUnsupported(detail) => {
                push_note(&self.messages, copy::REPOSITORY_LOAD_FAILED, Some(detail), cx);
                self.sync_operation_job(cx);
                cx.notify();
                return;
            }
            LoadEffect::Superseded => {
                self.pending.insert(LoadKind::Repository);
                return;
            }
            LoadEffect::Stopped => {
                self.pending.remove(&LoadKind::Repository);
                if matches!(self.state, RepositoryState::Ready(_)) {
                    return;
                }
                RepositoryState::Failed(copy::JOB_CANCELLED.to_owned())
            }
            LoadEffect::Failed(detail) => {
                push_note(&self.messages, copy::REPOSITORY_LOAD_FAILED, Some(detail.clone()), cx);
                RepositoryState::Failed(detail)
            }
        };
        if let Some(toolbar_height) = toolbar_height {
            let toolbar_shift = self.operation_toolbar_height() - toolbar_height;
            let offset = self.graph_scroll.offset();
            self.graph_scroll.set_offset(gpui::point(offset.x, offset.y - px(toolbar_shift)));
        }
        self.sync_graph_worktrees();
        self.sync_operation_job(cx);
        self.refresh_fetch_status(cx);
        if matches!(self.state, RepositoryState::Ready(_)) && !self.graph.in_flight() {
            self.finish_first_page(cx);
        }
        if !self.open_deferred {
            self.load_divergence(cx);
        }
        cx.notify();
    }

    fn save_open_summary(
        &mut self,
        summary: shared_types::RepositoryOpenSummary,
        cx: &mut Context<Self>,
    ) {
        if self.open_summary_sent.as_ref() == Some(&summary) {
            return;
        }
        self.open_summary_sent = Some(summary.clone());
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        WriteQueue::spawn(
            &self.open_summary_save,
            summary,
            copy::OPEN_SUMMARY_SAVE_FAILED,
            self.messages.clone(),
            move |summary| runtime.set_open_summary(path.clone(), summary),
            cx,
        );
    }

    fn load_subtrees(&mut self, cx: &mut Context<Self>) {
        if self.coalesced(LoadKind::Subtrees) {
            return;
        }
        let loading = self.runtime.load_subtrees(self.path.clone());
        self.spawn_single_flight(
            LoadKind::Subtrees,
            copy::JOB_LOADING_SUBTREES,
            loading,
            cx,
            |view, outcome, cx| {
                let listing = Listing::from_read(outcome);
                if listing.superseded() {
                    return;
                }
                let repository = Some(view.repository_label.clone());
                view.messages.update(cx, |messages, cx| {
                    messages.report_listing(
                        SUBTREES_MESSAGE_GROUP,
                        MessageKind::RepositorySubtreesFailed,
                        repository,
                        copy::SUBTREES_LOAD_FAILED,
                        listing.failure(),
                        cx,
                    )
                });
                view.management.set_subtrees(listing.clone());
                view.data_revision += 1;
                if let RepositoryState::Ready(data) = &mut view.state {
                    data.subtrees = listing;
                }
                cx.notify();
            },
        );
    }

    fn load_listings(&mut self, cx: &mut Context<Self>) {
        if self.coalesced(LoadKind::Listings) {
            return;
        }
        let loading = self.runtime.load_listings(self.path.clone());
        self.spawn_single_flight(
            LoadKind::Listings,
            copy::JOB_LOADING_LISTINGS,
            loading,
            cx,
            |view, outcome, cx| match outcome {
                Ok(listings) => view.apply_listings(listings, cx),
                Err(error) if is_superseded(&error) => {}
                Err(error) => view.report_operation_error(copy::LISTINGS_LOAD_FAILED, &error, cx),
            },
        );
    }

    fn apply_listings(&mut self, listings: DeferredListings, cx: &mut Context<Self>) {
        let DeferredListings { tags, worktrees, submodules } = listings;
        let repository = Some(self.repository_label.clone());
        self.messages.update(cx, |messages, cx| {
            let reports = [
                (
                    TAGS_MESSAGE_GROUP,
                    MessageKind::RepositoryTagsFailed,
                    copy::TAGS_LOAD_FAILED,
                    tags.failure(),
                ),
                (
                    WORKTREES_MESSAGE_GROUP,
                    MessageKind::RepositoryWorktreesFailed,
                    copy::WORKTREES_LOAD_FAILED,
                    worktrees.failure(),
                ),
                (
                    SUBMODULES_MESSAGE_GROUP,
                    MessageKind::RepositorySubmodulesFailed,
                    copy::SUBMODULES_LOAD_FAILED,
                    submodules.failure(),
                ),
            ];
            for (group, kind, summary, failure) in reports {
                if !failure.is_some_and(is_superseded) {
                    messages.report_listing(group, kind, repository.clone(), summary, failure, cx);
                }
            }
        });
        let superseded = tags.superseded() || worktrees.superseded() || submodules.superseded();
        self.data_revision += 1;
        let RepositoryState::Ready(data) = &mut self.state else {
            return;
        };
        if !tags.superseded() {
            data.tags = tags;
        }
        if !submodules.superseded() {
            data.submodules = submodules;
        }
        let (mut moved, mut unproven) = (false, false);
        if !worktrees.superseded() {
            if let Some(heads) = worktrees.detached_heads() {
                match self.history_worktrees.detached_heads() {
                    Some(built_from) => moved = heads != built_from,
                    None => {
                        unproven = heads.iter().any(|head| self.graph.index_of(head).is_none());
                    }
                }
            }
            if worktrees.listed().is_some() {
                self.history_worktrees = worktrees.clone();
            }
            data.worktrees = worktrees;
        }
        let (tags, worktrees, submodules) =
            (data.tags.clone(), data.worktrees.clone(), data.submodules.clone());
        self.management.set_worktrees(worktrees.clone());
        if let Some(index) = self.management.set_submodules(submodules) {
            self.management_action(ManagementAction::InspectSubmodule(index), cx);
        }
        self.release.set_tags(&tags);
        if let Listing::Listed(worktrees) = &worktrees {
            self.graph.set_worktrees(&self.path, worktrees);
            self.load_worktree_counts(worktrees, cx);
        }
        self.sync_graph_worktrees();
        if moved {
            self.reload_history(cx);
        } else if unproven {
            self.check_history(cx);
        }
        if superseded {
            self.load_listings(cx);
        }
        cx.notify();
    }

    fn check_history(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.graph.snapshot().map(str::to_owned) else {
            return;
        };
        let checking = self.runtime.history_snapshot(self.path.clone(), self.graph.seed_filter());
        self.spawn_single_flight(
            LoadKind::HistoryCheck,
            copy::JOB_LOADING_HISTORY,
            checking,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(current) if current == shown => {}
                Err(error) if !is_superseded(&error) => {
                    view.report_read_error(copy::HISTORY_LOAD_FAILED, &error, cx);
                }
                Ok(_) | Err(_) if view.graph.snapshot() == Some(shown.as_str()) => {
                    view.reload_history(cx)
                }
                Ok(_) | Err(_) => {}
            },
        );
    }

    fn load_deferred_open(&mut self, cx: &mut Context<Self>) {
        self.load_identity(cx);
        self.load_commit_prefix(cx);
        self.load_command_options(cx);
        self.load_open_pull_request_count(cx);
    }

    fn load_open_pull_request_count(&mut self, cx: &mut Context<Self>) {
        if self.pull_requests_untouched() {
            self.load_repository_pull_requests(false, cx);
        }
    }

    fn pull_requests_untouched(&self) -> bool {
        self.repository_pull_requests.body().is_none()
            && !self.repository_pull_requests.is_loading()
    }

    fn finish_first_page(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        if std::mem::take(&mut self.open_deferred) {
            self.open_probe.first_page_applied();
            self.reorder_due = true;
            if self.watch_settled {
                self.refresh_working(cx);
                self.load_listings(cx);
            }
            self.load_deferred_open(cx);
            self.load_divergence(cx);
            self.load_subtrees(cx);
            self.load_recoverable(cx);
            self.resolve_picture_origin(cx);
            self.load_attached_tracker_bindings(false, cx);
            self.refresh_code_index(cx);
        }
    }

    fn reload_history(&mut self, cx: &mut Context<Self>) {
        self.abandoned_reloads = 0;
        self.scroll_anchor = self.first_visible_anchor();
        self.restart_history(cx);
    }

    fn restart_history(&mut self, cx: &mut Context<Self>) {
        self.reveal_generation += 1;
        self.reveal_retries = 0;
        let target = self
            .revealing
            .take()
            .or_else(|| self.graph_selected.clone().filter(|_| self.graph.origin() > 0));
        self.graph.begin_reload();
        match target {
            Some(revision) => self.reveal_window(&revision, None, cx),
            None => {
                self.load_page(cx);
                self.verify_selection(cx);
            }
        }
    }

    fn load_history_preview(
        &mut self,
        seed_filter: Option<shared_types::GraphSeedFilter>,
        cx: &mut Context<Self>,
    ) {
        let loading = self.runtime.first_window_preview(self.path.clone(), seed_filter);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_history_preview(outcome, cx));
            }
        })
        .detach();
    }

    fn apply_history_preview(&mut self, outcome: Result<GraphPage>, cx: &mut Context<Self>) {
        match outcome.and_then(|page| self.graph.show_preview(page)) {
            Ok(true) => self.open_probe.mark(REPOSITORY_PREVIEW_APPLIED_EVENT),
            Ok(false) => {}
            Err(error) if is_superseded(&error) => {}
            Err(error) => self.report_history_failure(error.to_string(), cx),
        }
        cx.notify();
    }

    fn open_preview_summary(&self) -> Option<String> {
        let preview = self.open_preview.as_ref()?;
        Some(copy::open_preview_summary(preview.branch.as_deref(), preview.changed_files as usize))
    }

    fn load_page(&mut self, cx: &mut Context<Self>) {
        let request = self.graph.request();
        self.dispatch_page(request, cx);
    }

    fn load_before(&mut self, cx: &mut Context<Self>) {
        let request = self.graph.request_before();
        self.dispatch_page(request, cx);
    }

    fn dispatch_page(&mut self, request: Result<Option<PageRequest>>, cx: &mut Context<Self>) {
        let request = match request {
            Ok(Some(request)) => request,
            Ok(None) => return,
            Err(error) => {
                self.report_history_failure(error.to_string(), cx);
                return;
            }
        };
        self.open_probe.page_dispatched();
        let first_page_clock = self.open_probe.first_page_clock();
        let generation = request.generation;
        let loading = self.runtime.graph_page(self.path.clone(), request, first_page_clock);
        self.history_job_id(cx);
        let job = Rc::clone(&self.history_job);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            if let Some(clock) = first_page_clock {
                clock.emit(REPOSITORY_PAGE_RESULT_EVENT);
            }
            match this.upgrade() {
                Some(view) => {
                    view.update(cx, |view, cx| view.apply_page(generation, outcome, cx));
                }
                None => finish_orphaned_history_job(&job, &jobs, &messages, cx),
            }
        })
        .detach();
    }

    fn drop_retired_rows(&mut self, cx: &mut Context<Self>) {
        if let Some(retired) = self.graph.take_retired() {
            cx.background_executor().spawn(async move { drop(retired) }).detach();
        }
    }

    fn history_job_id(&mut self, cx: &mut Context<Self>) -> u64 {
        if let Some(id) = self.history_job.get() {
            return id;
        }
        let id = self.jobs.update(cx, |jobs, cx| jobs.start_routine(copy::JOB_LOADING_HISTORY, cx));
        self.history_job.set(Some(id));
        id
    }

    fn sync_history_job(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.history_job.get() else {
            return;
        };
        let settled = self.graph.history_job_outcome(self.find.query());
        if settled.is_some() {
            self.history_job.set(None);
        }
        let progress = match settled {
            Some(JobOutcome::Cancelled) => self.jobs.update(cx, |jobs, cx| jobs.discard(id, cx)),
            Some(outcome) => self.jobs.update(cx, |jobs, cx| jobs.finish(id, outcome, cx)),
            None => self.graph.loaded_count().and_then(|count| {
                self.jobs.update(cx, |jobs, cx| jobs.report(id, count, None, cx))
            }),
        };
        if let Err(error) = progress {
            push_note(&self.messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
        }
    }

    fn apply_page(&mut self, generation: u64, outcome: Result<GraphPage>, cx: &mut Context<Self>) {
        let shown_before = self.graph.display_len();
        let effect = self.graph.apply(generation, outcome);
        self.drop_retired_rows(cx);
        self.refresh_graph_hover();
        match effect {
            PageEffect::Restart => self.restart_history(cx),
            PageEffect::Failed(detail) | PageEffect::Unavailable(detail) => {
                self.report_history_failure(detail, cx);
                self.finish_first_page(cx);
            }
            PageEffect::Prepended => {
                self.abandoned_reloads = 0;
                let added = self.graph.display_len().saturating_sub(shown_before);
                let shifted = self.graph_scroll.offset().y - px(row_scroll_offset_px(added));
                self.graph_scroll.set_offset(gpui::point(px(0.0), shifted));
                self.follow_head(cx);
            }
            PageEffect::Applied if self.graph.staging() => self.load_page(cx),
            PageEffect::Applied => {
                self.abandoned_reloads = 0;
                if let Some(anchor) = self.scroll_anchor.take() {
                    self.shift_to_anchor(&anchor);
                }
                self.follow_head(cx);
                self.finish_first_page(cx);
            }
            PageEffect::Retry { before: false } => self.load_page(cx),
            PageEffect::Retry { before: true } => self.load_before(cx),
            PageEffect::Abandoned if self.abandoned_reloads < SUPERSEDED_RETRY_LIMIT => {
                self.abandoned_reloads += 1;
                self.scroll_anchor =
                    self.scroll_anchor.take().or_else(|| self.first_visible_anchor());
                self.restart_history(cx);
            }
            PageEffect::Abandoned | PageEffect::Stopped => self.finish_first_page(cx),
            PageEffect::Stale => {}
        }
        self.refresh_insights(cx);
        self.sync_history_job(cx);
        self.check_deferred_selection(cx);
        cx.notify();
    }

    fn history_settling(&self) -> bool {
        self.loads.in_flight() || self.graph.in_flight()
    }

    fn verify_selection(&mut self, cx: &mut Context<Self>) {
        self.cancel_flight(LoadKind::SelectionCheck, cx);
        self.selection_checks.defer();
        self.check_deferred_selection(cx);
    }

    fn check_deferred_selection(&mut self, cx: &mut Context<Self>) {
        if !self.history_settling() && self.selection_checks.take_deferred() {
            self.check_selection(cx);
        }
    }

    fn check_selection(&mut self, cx: &mut Context<Self>) {
        let selected = self.graph_members.members().to_vec();
        if selected.is_empty() {
            return;
        }
        let generation = self.selection_checks.begin();
        let checking = self.runtime.unreachable_commits(
            self.path.clone(),
            selected.clone(),
            self.graph.seed_filter(),
        );
        self.spawn_single_flight(
            LoadKind::SelectionCheck,
            copy::JOB_CHECKING_SELECTION,
            checking,
            cx,
            move |view, outcome, cx| view.apply_selection_check(generation, &selected, outcome, cx),
        );
    }

    fn apply_selection_check(
        &mut self,
        generation: u64,
        checked: &[String],
        outcome: Result<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        let unchanged = self.graph_members.members() == checked;
        match self.selection_checks.resolve(generation, self.history_settling(), unchanged, outcome)
        {
            CheckEffect::Clear => self.clear_selection(),
            CheckEffect::Recheck => self.check_selection(cx),
            CheckEffect::Report(reason) => self.report_history_failure(reason, cx),
            CheckEffect::Defer | CheckEffect::Stale | CheckEffect::Keep => {}
        }
        cx.notify();
    }

    fn reloads_graph(&self, data: &RepositoryData) -> bool {
        self.graph.status() == GraphStatus::Failed
            || self.graph.reload_pending()
            || match &self.state {
                RepositoryState::Ready(previous) => data.moves_graph(previous),
                _ => !self.open_deferred || (self.graph.is_empty() && !self.graph.in_flight()),
            }
    }

    fn first_visible_anchor(&self) -> Option<ScrollAnchor> {
        let row = scrolled_top(&self.graph_scroll, theme::COMMIT_ROW_HEIGHT_PX);
        if self.graph_scroll.offset().y >= px(0.0) {
            return None;
        }
        let sha = self.graph.anchor_sha_at(row)?.to_owned();
        let row = self.graph.display_index(&sha)?;
        Some(ScrollAnchor { sha, row })
    }

    fn held_anchor(&self) -> Option<ScrollAnchor> {
        let first = self.first_visible_anchor()?;
        self.selected_anchor().or(Some(first))
    }

    fn selected_anchor(&self) -> Option<ScrollAnchor> {
        let top = scrolled_top(&self.graph_scroll, theme::COMMIT_ROW_HEIGHT_PX);
        let shown = top..top + viewport_rows(&self.graph_scroll, theme::COMMIT_ROW_HEIGHT_PX);
        let sha = self.graph_selected.clone()?;
        let row = self.graph.display_index(&sha).filter(|row| shown.contains(row))?;
        Some(ScrollAnchor { sha, row })
    }

    fn shift_to_anchor(&mut self, anchor: &ScrollAnchor) {
        let Some(row) = self.graph.display_index(&anchor.sha) else {
            return;
        };
        let shift = px((row as f32 - anchor.row as f32) * theme::COMMIT_ROW_HEIGHT_PX);
        self.graph_scroll.set_offset(gpui::point(px(0.0), self.graph_scroll.offset().y - shift));
    }

    fn report_history_failure(&self, detail: String, cx: &mut Context<Self>) {
        push_note(&self.messages, copy::HISTORY_LOAD_FAILED, Some(detail), cx);
    }

    fn close_subviews(&mut self) {
        self.issues.close();
        self.triage.close();
        self.stack.close();
        self.close_local_review();
        self.insights.close();
        self.insights_subscription = None;
    }

    pub fn guard_conflicts_choices(&mut self, cx: &mut Context<Self>) -> bool {
        let dirty = self.operations.conflicts.as_ref().is_some_and(ConflictsModel::has_choices);
        if dirty {
            self.operations.conflicts_leave_confirm = true;
            self.conflicts_leave.open();
            cx.notify();
        }
        !dirty
    }

    fn close_panels(&mut self, cx: &mut Context<Self>) -> bool {
        let leaving = self.guard_conflicts_choices(cx);
        if leaving {
            self.close_panels_keeping_conflicts();
        }
        leaving
    }

    fn close_panels_keeping_conflicts(&mut self) {
        self.card.dismiss();
        self.branch_card.dismiss();
        self.dismiss_dependency_card();
        self.dismiss_blame_card();
        self.stack_pr_card.dismiss();
        self.dismiss_issue_card();
        self.toolbar_menu = None;
        self.views_menu_open = false;
        RepositorySurfaces {
            commands: &mut self.commands,
            operations: &mut self.operations,
            management: &mut self.management,
            history_purge: &mut self.history_purge,
        }
        .close_keeping_conflicts();
        self.settings.close();
        self.release.close();
        self.branch_review.close();
    }

    fn overlay_open(&self) -> bool {
        self.operations.panel_open()
            || self.management.tab().is_some()
            || self.history_purge.is_open()
            || self.release.is_open()
            || self.branch_review.is_open()
            || self.settings.tab().is_some()
    }

    fn overlay_stack(&self, cx: &mut Context<Self>) -> Option<Scrollable<Div>> {
        (self.operations.panel_open()
            || self.history_purge.is_open()
            || self.release.is_open()
            || self.branch_review.is_open()
            || self.settings.tab().is_some())
        .then(|| {
            div()
                .debug_selector(|| REPOSITORY_OVERLAY_ID.to_owned())
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .scroll_y(REPOSITORY_OVERLAY_ID)
                .children(self.operation_panels(cx).into_iter().map(fill_overlay))
                .children(self.settings_panel(cx).map(fill_overlay))
                .children(self.history_purge_panel(cx).map(fill_overlay))
                .children(self.release_panel(cx).map(fill_overlay))
                .children(self.branch_review_panel(cx).map(fill_overlay))
        })
    }

    fn close_topmost_surface(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dismiss_issue_card() {
            cx.notify();
        } else if let Some(index) = self.operations.rebase.as_ref().and_then(RebaseDraft::open_menu)
        {
            self.operation_action(OperationAction::ToggleStepMenu(index), cx);
        } else if self.undo.confirmation.is_some() {
            self.cancel_undo(cx);
        } else if self.graph_menu.is_some() {
            self.close_ref_menu(cx);
        } else if self.toolbar_menu.is_some() || self.management.branch_form_open() {
            self.menu_action(MenuAction::Dismiss, cx);
        } else if self.views_menu_open {
            self.dismiss_views_menu(cx);
        } else if self.switcher_menu.is_some() {
            self.dismiss_switcher(cx);
        } else if self.commands.open().is_some() {
            self.command_action(CommandAction::Close, cx);
        } else if self.revision_browser_open() {
            self.revision_browser.close();
            cx.notify();
        } else if self.context.is_open() {
            self.context_action(ContextAction::Dismiss, cx);
        } else if self.management.base_menu_is_open() {
            self.management_action(ManagementAction::SetHealthBaseMenu(false), cx);
        } else if self.management.has_pending() {
            self.management_action(ManagementAction::Cancel, cx);
        } else if self.management.tab().is_some() {
            self.management_action(ManagementAction::Close, cx);
        } else if self.close_workers() {
            cx.notify();
        } else if self.release.is_open() {
            self.release.close();
            cx.notify();
        } else if self.branch_review.is_open() {
            self.branch_review.close();
            cx.notify();
        } else if self.shown_stash.is_some() {
            self.leave_stash();
            cx.notify();
        } else if self.diff_pane.collapse() {
            self.drag = None;
            cx.notify();
        } else {
            return false;
        }
        true
    }

    fn surface_open(&self) -> bool {
        self.graph_menu.is_some()
            || self.pill_card.pinned()
            || self.toolbar_menu.is_some()
            || self.management.branch_form_open()
            || self.switcher_menu.is_some()
            || self.views_menu_open
            || self.commands.open().is_some()
            || self.management.tab().is_some()
            || self.release.is_open()
            || self.branch_review.is_open()
            || self.context.is_open()
            || self.submodule_modal_open()
            || self.discards_modal_open()
            || self.discard_prompt.is_some()
            || self.revision_browser_open()
            || self.rejected_push.pending.is_some()
    }

    fn management_overlay(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.worktrees_modal_open() || self.submodule_modal_open() || self.discards_modal_open()
        {
            return None;
        }
        let panel = self.management_panel(cx)?;
        Some(
            div()
                .id(MANAGEMENT_OVERLAY_ID)
                .debug_selector(|| MANAGEMENT_OVERLAY_ID.to_owned())
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .w(px(theme::MANAGEMENT_OVERLAY_WIDTH_PX))
                .occlude()
                .border_l_1()
                .border_color(rgb(theme::palette().border))
                .bg(rgb(theme::palette().surface_raised))
                .child(div().size_full().scroll_y(MANAGEMENT_OVERLAY_SCROLL_ID).child(panel)),
        )
    }

    fn recovery_body(
        &self,
        notice: Option<RecoveryNotice>,
        selector: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let reopen = cx.entity();
        let locate = cx.entity();
        let remove = cx.entity();
        let path = self.path.clone();
        let title = if self.shows_path() {
            copy::home_relative(&self.path)
        } else {
            self.repository_label.to_string()
        };
        repository_recovery(
            title,
            self.remote_host.clone(),
            self.shows_path(),
            notice,
            selector,
            RecoveryHandlers {
                reopen: Box::new(move |_, _, cx| reopen.update(cx, |view, cx| view.reload(cx))),
                locate: Box::new(move |_, _, cx| {
                    locate.update(cx, |_, cx| cx.emit(RepositoryEvent::PickRepository))
                }),
                remove: Box::new(move |_, _, cx| {
                    remove.update(cx, |_, cx| {
                        cx.emit(RepositoryEvent::RemoveRecent(path.display().to_string()))
                    })
                }),
            },
        )
    }

    fn mark_unavailable(&mut self, reason: RepositoryUnavailableReason, cx: &mut Context<Self>) {
        let group = self.notice_group(REPOSITORY_UNAVAILABLE_GROUP);
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group_except(&group, &[unavailable_line(reason)], cx)
        });
        self.selection_checks.cancel();
        self.ownership_subscription = None;
        self.ownership.reset();
        self.cancel_flights(cx);
        self.forget_worktree_reads(cx);
        self.divergence_requested.clear();
        self.diff.reset();
        self.review_diff.reset();
        self.detail_mut().inspection_mut().close();
        self.detail_mut().blame_mut().disable();
        let kept_conflict_choices =
            self.operations.conflicts.as_ref().is_some_and(ConflictsModel::has_choices);
        self.close_panels_keeping_conflicts();
        if kept_conflict_choices {
            push_note(&self.messages, copy::CONFLICT_CHOICES_KEPT_UNAVAILABLE, None, cx);
        }
        self.close_subviews();
        self.repository_pull_requests.close();
        self.subview = RepositorySubview::History;
        self.working.mark_unavailable(reason);
        self.data_revision += 1;
        self.state = RepositoryState::Unavailable(reason);
        self.sync_graph_worktrees();
        self.refresh_coupling(cx);
    }

    fn apply_watch_start_failure(
        &mut self,
        generation: u64,
        effect: &WatchStartEffect,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = self.loads.watch_unavailable(generation, effect) {
            self.mark_unavailable(reason, cx);
            cx.notify();
        }
    }

    fn apply_watch(&mut self, event: RepositoryWatchEvent, cx: &mut Context<Self>) {
        if let Some(reason) = event.unavailable_reason {
            self.mark_unavailable(reason, cx);
            cx.notify();
        } else if let Some(detail) = event.error {
            push_note(&self.messages, copy::REPOSITORY_WATCH_FAILED, Some(detail), cx);
        } else {
            self.refresh_impact(&event.impact, cx);
        }
    }

    fn settle_watch(&mut self, unchanged: bool, cx: &mut Context<Self>) {
        self.watch_settled = true;
        if !unchanged {
            self.refresh_impact(&RepositoryWatchImpact::everything(), cx);
        } else if !self.open_deferred && !matches!(self.state, RepositoryState::Unavailable(_)) {
            self.refresh_working(cx);
            self.load_listings(cx);
        }
    }

    pub(crate) fn refresh_impact(
        &mut self,
        impact: &RepositoryWatchImpact,
        cx: &mut Context<Self>,
    ) {
        let (stale, submodules) = match &self.state {
            RepositoryState::Ready(data) => (
                impact.repository || (impact.current && data.operation().is_some()),
                data.submodules.listed().is_some_and(|listing| !listing.entries.is_empty()),
            ),
            _ => (true, false),
        };
        if stale && impact.every_checkout {
            self.reload(cx);
        } else if stale {
            if !impact.current {
                self.working_unread = true;
            } else if !self.open_deferred && matches!(self.state, RepositoryState::Ready(_)) {
                self.refresh_current(cx);
            }
            self.start_reload(cx);
        } else {
            if impact.current {
                self.refresh_current(cx);
            }
            if impact.current && submodules {
                self.load_listings(cx);
            }
            self.reread_worktrees(impact.checkouts.iter().filter_map(|root| root.to_str()), cx);
        }
        if impact.touches_checkout() {
            cx.emit(RepositoryEvent::WorkingTreeChanged);
        }
    }

    fn refresh_current(&mut self, cx: &mut Context<Self>) {
        if self.inspected.is_some() {
            self.load_working(WorkingTarget::Current, cx);
        } else {
            self.refresh_working(cx);
        }
    }

    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(view) = saved_view_id(id) {
            cx.emit(RepositoryEvent::OpenSavedPullRequestView(view.to_owned()));
            return;
        }
        match &self.state {
            RepositoryState::Ready(data) if data.names_stash(id) => {
                let stash = data.stash_entry(id).cloned();
                self.show_stash(id, stash, cx);
            }
            RepositoryState::Ready(data) if data.names_worktree(id) => {
                let path = data.worktree_path(id).map(str::to_owned);
                if self.select_listed_worktree(path, cx) {
                    if self.shown_stash.is_some() {
                        self.clear_selection();
                    }
                    self.selected = Some(id.to_owned());
                }
            }
            RepositoryState::Ready(data) if data.names_submodule(id) => {
                let index = data.submodule_index(id);
                self.select_submodule(id, index, cx);
            }
            _ => {
                self.selected = Some(id.to_owned());
                if self.shown_stash.is_some() {
                    self.clear_selection();
                }
                self.focus_graph_on_ref(id, cx);
            }
        }
        cx.notify();
    }

    fn select_submodule(&mut self, id: &str, index: Option<usize>, cx: &mut Context<Self>) {
        let Some(index) = index else {
            push_note(&self.messages, copy::SUBMODULE_PATH_UNAVAILABLE, None, cx);
            return;
        };
        if !self.release_source(cx) {
            return;
        }
        self.supersede_reveal();
        self.close_inspection();
        self.clear_selection();
        self.selected = Some(id.to_owned());
        if self.inspector.is_collapsed() {
            self.inspector.toggle();
        }
        self.management_action(ManagementAction::InspectSubmodule(index), cx);
    }

    fn select_listed_worktree(&mut self, path: Option<String>, cx: &mut Context<Self>) -> bool {
        match path {
            Some(path) => self.select_worktree(&path, cx),
            None => {
                push_note(&self.messages, copy::WORKTREE_PATH_UNAVAILABLE, None, cx);
                false
            }
        }
    }

    pub(super) fn stashes(&self) -> &[StashEntry] {
        match &self.state {
            RepositoryState::Ready(data) => data.stashes.as_slice(),
            _ => &[],
        }
    }

    fn sync_shown_stash(&mut self, data: &RepositoryData, cx: &mut Context<Self>) {
        let Some(oid) = self.shown_stash.as_ref().map(|preview| preview.oid().to_owned()) else {
            return;
        };
        match data.stash_id_for_oid(&oid) {
            Some(id) => self.selected = Some(id),
            None => {
                self.leave_stash();
                self.refuse_management(copy::REFUSAL_STASH_GONE, cx);
            }
        }
    }

    fn release_shown_stash(&mut self, operations: &[MutationOperation]) {
        let Some(shown) = self.shown_stash.as_ref().map(StashPreview::oid) else {
            return;
        };
        let removes_shown = operations.iter().any(|operation| match operation {
            MutationOperation::PopStash { request } => request.oid == shown,
            MutationOperation::DropStash { request } => request.oid == shown,
            _ => false,
        });
        if removes_shown {
            self.leave_stash();
        }
    }

    fn show_stash(&mut self, id: &str, stash: Option<StashEntry>, cx: &mut Context<Self>) {
        let Some(stash) = stash else {
            self.refuse_management(copy::REFUSAL_TARGET_CHANGED, cx);
            return;
        };
        if !self.release_source(cx) {
            return;
        }
        self.supersede_reveal();
        self.close_inspection();
        self.clear_selection();
        self.selected = Some(id.to_owned());
        self.shown_stash = Some(StashPreview::new(stash));
        self.load_stash_part(cx);
        self.open_diff(cx);
    }

    fn load_stash_part(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = &self.shown_stash else {
            return;
        };
        let subject = stash_label(preview.stash());
        self.compare_files_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.compare_file = None;
        let loading = self.runtime.working_diff(self.path.clone(), preview.target());
        self.load_diff_with(&subject, loading, DiffSlot::History, cx);
    }

    fn show_untracked_when_tracked_empty(&mut self, cx: &mut Context<Self>) {
        let tracked_shown =
            self.shown_stash.as_ref().is_some_and(|preview| preview.part() == StashPart::Tracked);
        if tracked_shown && self.diff.is_empty() {
            self.select_stash_part(StashPart::Untracked, cx);
        }
    }

    fn select_stash_part(&mut self, part: StashPart, cx: &mut Context<Self>) {
        let changed = self.shown_stash.as_mut().is_some_and(|preview| preview.select(part));
        if changed {
            self.load_stash_part(cx);
        }
    }

    fn stash_part_tabs(&self, preview: &StashPreview, cx: &mut Context<Self>) -> Div {
        let loaded =
            (self.diff.status() == DiffStatus::Ready).then(|| self.diff.file_titles().count());
        let tabs = preview
            .tabs()
            .into_iter()
            .map(|part| {
                let selected = preview.part() == part;
                centre_tab(
                    &CentreTabView {
                        id: part.id(),
                        label: part.label(),
                        count: loaded.filter(|_| selected),
                        tone: None,
                        selected,
                    },
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.select_stash_part(part, cx)
                    }),
                )
                .into_any_element()
            })
            .collect();
        centre_bar(vec![tab_track(tabs).into_any_element()], Vec::new())
    }

    fn stash_command(&mut self, command: StashCommand, cx: &mut Context<Self>) {
        let Some(stash) = self.shown_stash.as_ref().map(|preview| preview.stash().clone()) else {
            return;
        };
        let Some(row) = self.selected.clone() else {
            return;
        };
        match command {
            StashCommand::Apply => {
                self.management_action(ManagementAction::ApplyStash(stash.index), cx)
            }
            StashCommand::Pop => {
                self.management_action(ManagementAction::PopStash(stash.index), cx)
            }
            StashCommand::CopyPatch => self.copy_stash_patch(&stash, cx),
            StashCommand::AskDrop => self.step_stash_drop(StashDropStep::Ask, &row, cx),
            StashCommand::ConfirmDrop => self.step_stash_drop(StashDropStep::Confirm, &row, cx),
            StashCommand::CancelDrop => self.step_stash_drop(StashDropStep::Cancel, &row, cx),
            StashCommand::ShowBase => {
                self.leave_stash();
                self.reveal_commit(&stash.parent_oid, cx);
                cx.notify();
            }
        }
    }

    fn stash_centre(&self, preview: &StashPreview, cx: &mut Context<Self>) -> Div {
        let on_command: ActionHandler<StashCommand> = Self::bind(&cx.entity(), Self::stash_command);
        let files = (self.diff.status() == DiffStatus::Ready).then(|| {
            self.diff_file_list(cx).flex_none().w(px(theme::STASH_FILES_WIDTH_PX)).h_full()
        });
        let reference = preview.reference();
        let meta = preview.meta(chrono::Utc::now().timestamp());
        let base = short_oid(&preview.stash().parent_oid);
        let confirming_drop =
            self.confirming_stash.is_some() && self.confirming_stash == self.selected;
        stash_page(
            &StashPage {
                reference: &reference,
                message: &preview.stash().message,
                meta: &meta,
                base: &base,
                confirming_drop,
            },
            &on_command,
            self.stash_part_tabs(preview, cx),
            files,
            self.diff_surface(cx),
        )
    }

    fn focus_graph_on_ref(&mut self, id: &str, cx: &mut Context<Self>) {
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        let Some(revision) = data.ref_target(id) else {
            if data.names_ref(id) {
                push_note(&self.messages, copy::REF_TARGET_UNAVAILABLE, Some(id.to_owned()), cx);
            }
            return;
        };
        self.reveal_commit(&revision, cx);
    }

    fn select_find_scope(&mut self, scope: FindScope, cx: &mut Context<Self>) {
        if self.code_search.scope() == scope {
            return;
        }
        self.stop_file_search(cx);
        self.code_search.set_scope(scope);
        if !self.find.query().is_empty() {
            match scope {
                FindScope::Commits => {}
                FindScope::Files => self.run_file_search(true, cx),
                FindScope::History => self.run_code_search(cx),
            }
        }
        self.focus_find(cx);
    }

    pub fn open_code_search(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        self.select_find_scope(FindScope::Files, cx);
        self.focus_find(cx);
    }

    fn stop_file_search(&mut self, cx: &mut Context<Self>) {
        self.file_search_debounce = None;
        self.cancel_flight(LoadKind::FileSearch, cx);
    }

    fn edit_file_search(&mut self, cx: &mut Context<Self>) {
        self.stop_file_search(cx);
        if self.code_search.edit_files(self.find.query()) {
            self.file_search_debounce =
                Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    cx.background_executor().timer(theme::CODE_SEARCH_DEBOUNCE).await;
                    if let Some(view) = this.upgrade() {
                        view.update(cx, |view, cx| view.run_file_search(true, cx));
                    }
                }));
        }
        cx.notify();
    }

    fn run_file_search(&mut self, build_index: bool, cx: &mut Context<Self>) {
        let query = self.find.query().to_owned();
        if query.len() > theme::CODE_SEARCH_MAX_PATTERN_BYTES {
            push_note(&self.messages, copy::CODE_SEARCH_TOO_LONG, None, cx);
            return;
        }
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        let Some(generation) = self.code_search.begin_files(&query) else {
            return;
        };
        let loading = self.runtime.code_search(self.path.clone(), query.clone());
        self.spawn_single_flight(
            LoadKind::FileSearch,
            copy::JOB_FILE_SEARCH,
            loading,
            cx,
            move |view, outcome, cx| match view.code_search.apply_files(generation, &query, outcome)
            {
                CodeSearchEffect::Failed(detail) => {
                    push_note(&view.messages, copy::CODE_SEARCH_FILES_FAILED, Some(detail), cx);
                }
                CodeSearchEffect::Applied => {
                    view.file_hits_scroll.scroll_to_item(view.code_search.selected_child());
                    if build_index
                        && view.code_search.incomplete()
                        && view.code_indexing == code_index::CodeIndexing::Idle
                    {
                        view.refresh_code_index(cx);
                    }
                }
                CodeSearchEffect::Stale => {}
            },
        );
        cx.notify();
    }

    fn step_results(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.code_search.scope() == FindScope::Files {
            self.code_search.step(forward);
            self.file_hits_scroll.scroll_to_item(self.code_search.selected_child());
            cx.notify();
        } else {
            self.step_find(forward, cx);
        }
    }

    fn submit_file_search(&mut self, cx: &mut Context<Self>) {
        if self.code_search.answers(self.find.query())
            && self.code_search.selected_match().is_some()
        {
            self.open_file_match(self.code_search.selected(), cx);
        } else {
            self.stop_file_search(cx);
            self.run_file_search(true, cx);
        }
    }

    fn open_file_match(&mut self, position: usize, cx: &mut Context<Self>) {
        self.code_search.select(position);
        let Some(found) = self.code_search.selected_match().cloned() else {
            return;
        };
        let head = match &self.state {
            RepositoryState::Ready(data) => data.head_oid(&self.path),
            _ => None,
        };
        let Some(head) = head else {
            push_note(&self.messages, copy::CODE_SEARCH_FILES_FAILED, None, cx);
            return;
        };
        self.open_revision_file_at_line(head, found.path, found.line as usize, cx);
        cx.notify();
    }

    pub(super) fn focus_surface_search(&mut self, cx: &mut Context<Self>) {
        match self.subview {
            RepositorySubview::History => self.focus_find(cx),
            RepositorySubview::PullRequests => self.focus_search(REPO_PR_SEARCH_ID, cx),
            RepositorySubview::Dependencies => self.focus_search(DEPENDENCIES_SEARCH_ID, cx),
            RepositorySubview::Stacks | RepositorySubview::Issues | RepositorySubview::Insights => {
            }
        }
    }

    fn focus_find(&mut self, cx: &mut Context<Self>) {
        if !self.close_panels(cx) {
            return;
        }
        self.show_subview(RepositorySubview::History, cx);
        self.focus_search(GRAPH_FIND_ID, cx);
        cx.notify();
    }

    fn clear_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.clear();
        self.stop_file_search(cx);
        self.code_search.close();
        self.search_focus_pending = None;
        window.focus(&self.rows_focus, cx);
        cx.notify();
    }

    fn find_position(&self, hits: &VecDeque<usize>) -> Option<usize> {
        self.find.current().and_then(|sha| self.graph.hit_rank(hits, sha))
    }

    fn step_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let hits = self.graph.find_hits(self.find.query());
        let target = next_hit(self.find_position(&hits), hits.len(), forward)
            .and_then(|rank| self.graph.hit_sha(&hits, rank))
            .map(str::to_owned);
        cx.notify();
        let Some(sha) = target else {
            return;
        };
        let Some((_, parents)) = self.graph.locate(&sha) else {
            return;
        };
        self.find.set_current(sha.clone());
        self.select_commit(&sha, parents, SelectionGesture::Replace, cx);
        self.scroll_graph_to_sha(&sha);
    }

    fn keep_selection_in_view(&mut self) {
        let measured = f32::from(self.graph_scroll.bounds().size.height);
        let previous = std::mem::replace(&mut self.graph_viewport_px, measured);
        if previous <= 0.0 || measured <= 0.0 || previous == measured {
            return;
        }
        let Some(row) =
            self.graph_selected.as_deref().and_then(|sha| self.graph.display_index(sha))
        else {
            return;
        };
        let top = row_scroll_offset_px(row);
        let offset = -f32::from(self.graph_scroll.offset().y);
        if top >= offset && top + theme::COMMIT_ROW_HEIGHT_PX <= offset + previous {
            reveal_row(&self.graph_scroll, row, theme::COMMIT_ROW_HEIGHT_PX);
        }
    }

    fn scroll_graph_to_sha(&mut self, sha: &str) {
        if let Some(row) = self.graph.display_index(sha) {
            self.graph_scroll.set_offset(gpui::point(px(0.0), px(-row_scroll_offset_px(row))));
        }
    }

    fn toggle_insights(&mut self, cx: &mut Context<Self>) {
        self.graph_insights.toggle();
        if !self.graph_insights.is_enabled() {
            self.graph_heat.select(None);
        }
        self.refresh_insights(cx);
        cx.notify();
    }

    fn refresh_insights(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.graph.snapshot().map(str::to_owned) else {
            return;
        };
        if !self.graph_insights.wants_load(&snapshot) {
            return;
        }
        self.graph_insights.begin_load();
        let loading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::GraphDateMap { snapshot },
            ReadResult::into_graph_date_map,
        );
        self.spawn_loading(copy::JOB_GRAPH_INSIGHTS, loading, cx, |view, outcome, _| {
            view.graph_insights.finish_load(outcome.ok())
        });
    }

    fn select_heat_metric(&mut self, metric: Option<GraphHeatMetric>, cx: &mut Context<Self>) {
        self.graph_heat.select(metric);
        cx.notify();
    }

    fn sync_graph_heat(&mut self, window: Range<usize>, cx: &mut Context<Self>) {
        if self.graph_heat.metric().is_none() {
            return;
        }
        let Some(snapshot) = self.graph.snapshot() else {
            return;
        };
        let Some(span) = self.graph.commit_positions(window) else {
            return;
        };
        let Some(request) = self.graph_heat.plan(snapshot, span) else {
            return;
        };
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(GRAPH_HEAT_REQUEST_DELAY).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.load_graph_heat(request, cx));
            }
        })
        .detach();
    }

    fn load_graph_heat(&mut self, request: HeatRequest, cx: &mut Context<Self>) {
        if !self.graph_heat.is_wanted(&request) {
            return;
        }
        let loading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::GraphHeatRange {
                snapshot: request.snapshot.clone(),
                start: request.start,
                count: request.count,
                metric: request.metric,
            },
            ReadResult::into_graph_heat_range,
        );
        self.spawn_loading(
            copy::JOB_GRAPH_HEAT,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(range) => view.graph_heat.apply(range),
                Err(error) => {
                    if view.graph_heat.first_failure(&request) {
                        view.report_read_error(copy::GRAPH_HEAT_LOAD_FAILED, &error, cx);
                    }
                }
            },
        );
    }

    fn pick_insight_bin(&mut self, bin: usize, cx: &mut Context<Self>) {
        let Some(range) = self.graph_insights.click_bin(bin) else {
            cx.notify();
            return;
        };
        let (from, to) = match self.graph_insights.bounds(range) {
            Ok(bounds) => bounds,
            Err(error) => {
                self.graph_insights.clear();
                push_failure(&self.messages, copy::GRAPH_INSIGHTS_RANGE_INVALID, &error, cx);
                cx.notify();
                return;
            }
        };
        let Some(snapshot) = self.graph_insights.map().map(|map| map.snapshot.clone()) else {
            return;
        };
        let locating = self.runtime.graph_range_first_commit(self.path.clone(), snapshot, from, to);
        self.spawn_tracked(copy::JOB_REVEALING_COMMIT, locating, cx, |view, outcome, cx| {
            match outcome {
                Ok((_, Some(sha))) => view.scroll_to_commit(&sha, cx),
                Ok((_, None)) => view.graph_insights.mark_empty(true),
                Err(_) => view.graph_insights.clear(),
            }
        });
    }

    fn clear_insights(&mut self, cx: &mut Context<Self>) {
        self.graph_insights.clear();
        cx.notify();
    }

    fn scroll_to_commit(&mut self, sha: &str, cx: &mut Context<Self>) {
        self.supersede_reveal();
        self.reveal_retries = 0;
        if self.show_revealed(sha, cx) {
            return;
        }
        let known_snapshot = self.graph.snapshot().map(str::to_owned);
        self.reveal_window(sha, known_snapshot, cx);
    }

    fn toggle_history_menu(&mut self, cx: &mut Context<Self>) {
        self.history_menu_open = !self.history_menu_open;
        cx.notify();
    }

    fn close_history_menu(&mut self, cx: &mut Context<Self>) {
        self.history_menu_open = false;
        cx.notify();
    }

    fn compare_selected(&mut self, cx: &mut Context<Self>) {
        if let Some((old, new)) = self.compare_order() {
            self.compare_commits(old, new, cx);
        }
    }

    fn open_compare_form(&mut self, cx: &mut Context<Self>) {
        self.history_menu_open = false;
        self.compare_ref_menu = None;
        if self.compare_form.is_open() {
            self.compare_form.close();
        } else {
            self.compare_form.open();
            self.search_focus_pending = Some(COMPARE_OLD_INPUT_ID);
        }
        cx.notify();
    }

    fn run_compare_form(&mut self, cx: &mut Context<Self>) {
        let Some((old, new)) = self.compare_form.request() else {
            push_note(&self.messages, copy::COMPARE_NEEDS_REVISIONS, None, cx);
            return;
        };
        let path = self.compare_form.path_limit();
        let subject = copy::compare_subject(&old, &new, path.as_deref());
        self.open_compare(subject, old, new, path, cx);
    }

    pub(super) fn edit_compare_field(
        &mut self,
        field: CompareField,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if !self.compare_form.edit(field, text) {
            let key = MessageKey {
                group: COMPARE_MESSAGE_GROUP.to_owned(),
                kind: MessageKind::CompareRevisionTooLong,
                code: None,
            };
            self.messages.update(cx, |messages, cx| {
                messages.push_keyed(key, copy::COMPARE_REVISION_TOO_LONG, None, cx)
            });
        }
        cx.notify();
    }

    fn compare_input(&self, field: CompareField, cx: &mut Context<Self>) -> Div {
        let id = match field {
            CompareField::Old => COMPARE_OLD_INPUT_ID,
            CompareField::New => COMPARE_NEW_INPUT_ID,
            CompareField::Path => COMPARE_PATH_INPUT_ID,
        };
        let input =
            self.search_field(id).on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_ENTER {
                    this.run_compare_form(cx);
                } else if event.keystroke.key == KEY_ESCAPE {
                    this.compare_form.close();
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        let (picker, label) = match field {
            CompareField::Old => (COMPARE_OLD_REF_PICKER, copy::COMPARE_OLD_REF_TITLE),
            CompareField::New => (COMPARE_NEW_REF_PICKER, copy::COMPARE_NEW_REF_TITLE),
            CompareField::Path => return input,
        };
        #[derive(Clone)]
        enum Pick {
            Menu(bool),
            Reference(String),
        }
        let entity = cx.entity();
        let on_pick: ActionHandler<Pick> = Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| {
                match action {
                    Pick::Menu(open) => view.compare_ref_menu = open.then_some(field),
                    Pick::Reference(reference) => {
                        view.edit_compare_field(field, reference, cx);
                        view.compare_ref_menu = None;
                    }
                }
                cx.notify();
            })
        });
        let open = self.compare_ref_menu == Some(field);
        let choices: Vec<_> = match &self.state {
            RepositoryState::Ready(data) if open => data
                .branches
                .iter()
                .filter(|branch| {
                    matches!(branch.kind, RefKind::LocalBranch | RefKind::RemoteBranch)
                })
                .map(|branch| branch.full_name.clone())
                .chain(
                    data.tags
                        .listed()
                        .into_iter()
                        .flatten()
                        .map(|tag| format!("{COMPARE_TAG_REF_PREFIX}{tag}")),
                )
                .map(|reference| (reference.clone(), Pick::Reference(reference)))
                .collect(),
            _ => Vec::new(),
        };
        layout::column(layout::COMPACT)
            .child(crate::molecules::select_row(
                picker,
                label,
                copy::COMPARE_PICK_REF,
                crate::molecules::SelectState { open, enabled: true },
                Pick::Menu,
                choices,
                &on_pick,
            ))
            .child(input)
    }

    pub(super) fn compare_with_head(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        let head = self.working.head_sha().map(str::to_owned);
        match (head, target) {
            (Some(head), Some(target)) => self.compare_commits(head, target, cx),
            _ => push_note(&self.messages, copy::COMPARE_NEEDS_COMMIT, None, cx),
        }
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar.toggle();
        cx.notify();
    }

    pub(super) fn sidebar_sections(&self, data: &RepositoryData) -> Vec<RefSection> {
        let current = data
            .worktrees
            .listed()
            .and_then(|listing| current_worktree(&self.path, listing))
            .zip(self.working.change_counts())
            .map(|(tree, counts)| (tree.path.as_str(), WorktreeReadout::Counts(counts)));
        let text_query = if contains_revision(&self.filter).is_some() { "" } else { &self.filter };
        self.sidebar_layout.arrange(with_saved_views(
            with_worktree_readouts(
                self.branch_contains.restrict(self.base_sections(data, text_query)),
                &self.worktree_counts,
                current,
            ),
            &self.saved_views,
            &self.repository_pull_requests.view_chips(),
            self.repository_pull_requests.open_count(),
            &self.filter,
        ))
    }

    fn base_sections(&self, data: &RepositoryData, query: &str) -> Vec<RefSection> {
        let clock = relative_bucket(SystemTime::now());
        let mut cache = self.base_sections.borrow_mut();
        match cache.as_ref() {
            Some(cached)
                if cached.revision == self.data_revision
                    && cached.clock == clock
                    && cached.query == query =>
            {
                cached.sections.clone()
            }
            _ => {
                let sections = sidebar_sections(data, query);
                *cache = Some(BaseSections {
                    revision: self.data_revision,
                    clock,
                    query: query.to_owned(),
                    sections: sections.clone(),
                });
                sections
            }
        }
    }

    pub(super) fn toggle_section(&mut self, kind: RefSectionKind, cx: &mut Context<Self>) {
        if let RepositoryState::Ready(data) = &self.state {
            let sections = self.sidebar_sections(data);
            if let Some(section) = sections.iter().find(|section| section.kind == kind) {
                let expanded = section.expanded(&self.section_states);
                self.section_states.insert(kind, !expanded);
            }
        }
        cx.notify();
    }

    fn leave_stash(&mut self) {
        self.selected = None;
        self.clear_selection();
    }

    fn clear_selection(&mut self) {
        self.supersede_reveal();
        self.context.close();
        self.shown_stash = None;
        self.confirming_stash = None;
        self.graph_selected = None;
        self.graph_members.clear();
        self.detail_mut().reset();
        self.diff.reset();
        self.dependencies_mut(DiffSlot::History).clear();
    }

    fn choose_commit(
        &mut self,
        sha: &str,
        parents: Vec<String>,
        gesture: SelectionGesture,
        cx: &mut Context<Self>,
    ) -> bool {
        self.dismiss_issue_card();
        let selected = self.select_commit(sha, parents, gesture, cx);
        if selected {
            self.open_diff(cx);
        }
        selected
    }

    fn select_commit(
        &mut self,
        sha: &str,
        parents: Vec<String>,
        gesture: SelectionGesture,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.release_source(cx) {
            return false;
        }
        self.supersede_reveal();
        self.close_inspection();
        self.shown_stash = None;
        self.close_ref_menu(cx);
        self.card.dismiss();
        self.card.set_cursor(Some(sha.to_owned()));
        match gesture {
            SelectionGesture::Replace => self.graph_members.replace(sha),
            SelectionGesture::Toggle => self.graph_members.toggle(sha),
            SelectionGesture::Range => {
                let range =
                    self.graph_members.anchor().and_then(|anchor| self.graph.range(anchor, sha));
                match range {
                    Some(shas) => self.graph_members.select_range(shas, sha),
                    None => self.graph_members.replace(sha),
                }
            }
        }
        self.graph_selected = self.graph_members.end().map(str::to_owned);
        let Some(end) = self.graph_selected.clone() else {
            self.clear_selection();
            cx.notify();
            return false;
        };
        match self.compare_order() {
            Some((old, new)) => self.load_short_compare(old, new, cx),
            None if end == sha => self.load_diff(sha, parents),
            None => {
                let end_parents = self.graph.detail(&end).map(|(node, _)| node.parents.clone());
                if let Some(end_parents) = end_parents {
                    self.load_diff(&end, end_parents);
                }
            }
        }
        self.load_detail(&end, cx);
        cx.notify();
        true
    }

    fn compare_order(&self) -> Option<(String, String)> {
        let (anchor, end) = self.graph_members.compare_endpoints()?;
        let (anchor_index, end_index) = (self.graph.index_of(anchor)?, self.graph.index_of(end)?);
        let (old, new) = if anchor_index > end_index { (anchor, end) } else { (end, anchor) };
        Some((old.to_owned(), new.to_owned()))
    }

    pub(super) fn compare_commits(&mut self, old: String, new: String, cx: &mut Context<Self>) {
        let subject = copy::compare_subject(&short_oid(&old), &short_oid(&new), None);
        self.open_compare(subject, old, new, None, cx);
    }

    fn open_compare(
        &mut self,
        subject: String,
        old: String,
        new: String,
        path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.load_compare(subject, old, new, path, cx);
        self.open_diff(cx);
        cx.notify();
    }

    fn load_short_compare(&mut self, old: String, new: String, cx: &mut Context<Self>) {
        let subject = copy::compare_subject(&short_oid(&old), &short_oid(&new), None);
        self.load_compare(subject, old, new, None, cx);
    }

    fn load_compare(
        &mut self,
        subject: String,
        old: String,
        new: String,
        path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.dependencies_mut(DiffSlot::History).set_commit(&new, std::slice::from_ref(&old));
        self.compare_files_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.compare_file = None;
        let generation = self.compare_files.begin(&subject, path.is_some());
        self.diff.begin(&subject);
        self.shown_compare = Some(ShownCompare { subject, workdir: None });
        let loading = self.runtime.compare_files(self.path.clone(), old, new, path);
        self.spawn_single_flight(
            LoadKind::Diff { review: false },
            copy::JOB_LOADING_DIFF,
            loading,
            cx,
            move |view, outcome, cx| view.apply_compare_files(generation, outcome, cx),
        );
    }

    fn apply_compare_files(
        &mut self,
        generation: u64,
        outcome: Result<RangeSummary>,
        cx: &mut Context<Self>,
    ) {
        match self.compare_files.apply(generation, outcome) {
            Some(Ok(())) if self.compare_files.entries().is_empty() => {
                let generation = self.diff.generation();
                self.diff.apply(generation, Ok(Vec::<DiffFile>::new()));
            }
            Some(Ok(())) => {
                if let Some(error) = self.compare_files.take_ancestry_error() {
                    push_note(
                        &self.messages,
                        copy::COMPARE_ANCESTRY_FAILED,
                        Some(error.to_string()),
                        cx,
                    );
                }
                self.load_compare_stats(generation, cx);
                self.load_dependencies(DiffSlot::History, cx);
                self.select_compare_file(0, cx);
            }
            Some(Err(error)) => {
                self.diff.fail();
                push_note(&self.messages, copy::DIFF_LOAD_FAILED, Some(error.to_string()), cx);
            }
            None => {}
        }
        cx.notify();
    }

    fn load_compare_stats(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(target) = self.compare_files.target().cloned() else {
            return;
        };
        let loading =
            self.runtime.diff_stats(self.path.clone(), target, self.compare_files.limited_paths());
        self.spawn_tracked(copy::JOB_LOADING_STATS, loading, cx, move |view, outcome, cx| {
            if let Some(Err(error)) = view.compare_files.apply_stats(generation, outcome) {
                push_note(&view.messages, copy::DETAIL_STATS_FAILED, Some(error.to_string()), cx);
            }
        });
    }

    pub(super) fn range_files(&self) -> Option<&CompareFiles> {
        let files = &self.compare_files;
        (self.comparing() && files.target().is_some()).then_some(files)
    }

    fn select_compare_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let range =
            self.range_files().map(|range| (range.request(index), range.subject().to_owned()));
        if let Some((request, subject)) = range {
            let Some((target, file)) = request else {
                push_note(&self.messages, copy::DETAIL_FILE_NOT_IN_DIFF, None, cx);
                return;
            };
            self.compare_file = Some(index);
            let loading = self.runtime.file_diff(
                self.path.clone(),
                target,
                file,
                self.diff.ignore_whitespace(),
            );
            self.load_diff_with(&subject, loading, DiffSlot::History, cx);
            self.select_dependency_file();
            cx.notify();
            return;
        }
        let Some(title) = self.diff.file_titles().nth(index).cloned() else {
            push_note(&self.messages, copy::DETAIL_FILE_NOT_IN_DIFF, None, cx);
            return;
        };
        self.compare_file = Some(index);
        self.show_loaded_file(&title, cx);
        self.select_dependency_file();
        cx.notify();
    }

    fn compared_file(&self) -> Option<usize> {
        self.compare_file.or_else(|| self.diff.focused())
    }

    fn diff_file_list(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let on_select: ActionHandler<usize> = Self::bind(&cx.entity(), Self::select_compare_file);
        let entries = match self.range_files() {
            Some(range) => range.entries(),
            None => self.diff.file_entries(),
        };
        windowed_file_selector(
            COMPARE_FILES_ID,
            &self.compare_files_scroll,
            entries,
            self.compared_file(),
            compare_file_id,
            std::convert::identity,
            &on_select,
        )
    }

    fn load_detail(&mut self, sha: &str, cx: &mut Context<Self>) {
        let Some((node, _)) = self.graph.detail(sha) else {
            self.detail_mut().mark_commit_missing(sha);
            self.settle_commit_diff(DiffModel::fail);
            return;
        };
        let parents = node.parents.clone();
        let header = CommitHeader {
            picture: self.graph.picture_of(&node.author.email),
            ..CommitHeader::new(node)
        };
        let generation = self.detail_mut().begin(header);
        self.detail_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        let loading = self.runtime.commit_files(self.path.clone(), sha.to_owned(), parents.clone());
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let sha = sha.to_owned();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_DETAIL, loading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_detail(generation, outcome, cx));
            }
            let mut stats = None;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, _| {
                    stats = view
                        .detail
                        .is_ready_for(generation)
                        .then(|| view.runtime.commit_stats(view.path.clone(), sha, parents));
                });
            }
            if let Some(loading) = stats {
                let outcome =
                    track_read(&jobs, &messages, copy::JOB_LOADING_STATS, loading, cx).await;
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| view.apply_stats(generation, outcome, cx));
                }
            }
        })
        .detach();
    }

    fn apply_stats(
        &mut self,
        generation: u64,
        outcome: Result<Vec<shared_types::DiffFileStats>>,
        cx: &mut Context<Self>,
    ) {
        if let DetailEffect::Failed(detail) = self.detail_mut().apply_stats(generation, outcome) {
            push_note(&self.messages, copy::DETAIL_STATS_FAILED, Some(detail), cx);
        }
        cx.notify();
    }

    fn detail_mut(&mut self) -> &mut DetailModel {
        Rc::make_mut(&mut self.detail)
    }

    fn detail_intent(&mut self, intent: DetailIntent, cx: &mut Context<Self>) {
        match intent {
            DetailIntent::Navigate(sha) => match self.graph.detail(&sha) {
                Some((node, _)) => {
                    let parents = node.parents.clone();
                    self.choose_commit(&sha, parents, SelectionGesture::Replace, cx);
                }
                None => {
                    self.detail_mut().inspection_mut().mark_outside_window();
                    cx.notify();
                }
            },
            DetailIntent::CopyHash(sha) => {
                cx.write_to_clipboard(ClipboardItem::new_string(sha.clone()));
                self.detail_mut().mark_copied(&sha);
                cx.notify();
            }
            DetailIntent::ToggleInspector => {
                self.inspector.toggle();
                cx.notify();
            }
            DetailIntent::ToggleTree => {
                self.detail_mut().toggle_tree();
                cx.notify();
            }
            DetailIntent::ToggleDirectory(path) => {
                self.detail_mut().toggle_directory(&path);
                cx.notify();
            }
        }
    }

    fn apply_detail(
        &mut self,
        generation: u64,
        outcome: Result<Vec<DiffFileSummary>>,
        cx: &mut Context<Self>,
    ) {
        match self.detail_mut().apply(generation, outcome) {
            DetailEffect::Failed(detail) => {
                self.settle_commit_diff(DiffModel::fail);
                push_note(&self.messages, copy::DETAIL_LOAD_FAILED, Some(detail), cx)
            }
            DetailEffect::Unavailable(reason) => {
                self.settle_commit_diff(DiffModel::mark_unavailable);
                if let Unavailable::Repository(reason) = reason {
                    self.push_repository_unavailable(reason, cx);
                } else {
                    push_note(&self.messages, reason.line(), Some(reason.detail().to_owned()), cx)
                }
            }
            DetailEffect::Applied if !self.comparing() => {
                self.load_dependencies(DiffSlot::History, cx);
                self.show_first_commit_file(cx);
            }
            DetailEffect::Stale | DetailEffect::Applied => {}
        }
        cx.notify();
    }

    fn push_repository_unavailable(
        &self,
        reason: RepositoryUnavailableReason,
        cx: &mut Context<Self>,
    ) {
        let group = self.notice_group(REPOSITORY_UNAVAILABLE_GROUP);
        let code = unavailable_line(reason);
        let key = MessageKey {
            group: group.clone(),
            kind: MessageKind::RepositoryUnavailable,
            code: Some(code.to_owned()),
        };
        let repository = Some(self.repository_label.clone());
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group_except(&group, &[code], cx);
            messages.push_keyed_in(
                key,
                MessageSeverity::Error,
                repository,
                copy::REPOSITORY_UNAVAILABLE,
                Some(code.to_owned()),
                cx,
            )
        });
    }

    fn settle_commit_diff(&mut self, settle: fn(&mut DiffModel)) {
        if !self.comparing() {
            settle(&mut self.diff);
        }
    }

    fn show_first_commit_file(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.detail_mut().select(0) else {
            let generation = self.diff.generation();
            self.diff.apply(generation, Ok(Vec::<DiffFile>::new()));
            return;
        };
        let path = file.path.to_string();
        self.load_commit_file(path, cx);
    }

    fn load_commit_file(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(sha) = self.graph_selected.clone() else {
            self.diff.fail();
            return;
        };
        let Some((node, _)) = self.graph.detail(&sha) else {
            self.diff.fail();
            return;
        };
        let parents = node.parents.clone();
        let short = short_oid(&sha);
        if self.diff.mode() == DiffMode::File && self.revision_file().is_some() {
            self.load_file_view(path.clone(), sha.clone(), cx);
        }
        let loading =
            self.scoped_diff(self.path.clone(), commit_diff_target(&sha, &parents), Some(path));
        self.load_diff_with(&short, loading, DiffSlot::History, cx);
    }

    fn revision_file(&self) -> Option<(String, String)> {
        let revision = self.graph_selected.clone().filter(|_| self.shown_stash.is_none())?;
        Some((self.detail.selected_path()?.to_owned(), revision))
    }

    fn load_file_view(&mut self, path: String, revision: String, cx: &mut Context<Self>) {
        let generation = self.file_gate.begin();
        self.file_content = FileState::default();
        let loading = self.runtime.file_at_revision(self.path.clone(), path, revision);
        self.spawn_tracked(copy::JOB_LOADING_FILE_VIEW, loading, cx, move |view, outcome, cx| {
            if view.file_gate.admits(generation)
                && let Some(error) = view.file_content.settle(outcome)
            {
                push_note(&view.messages, copy::FILE_VIEW_FAILED, Some(error.to_string()), cx);
            }
            cx.notify();
        });
    }

    fn set_diff_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        self.detail_mut().inspection_mut().close();
        self.diff.set_mode(mode);
        self.sync_blame(cx);
        match (mode, self.revision_file()) {
            (DiffMode::File, Some((path, revision))) => self.load_file_view(path, revision, cx),
            _ => {
                self.file_gate.begin();
                self.file_content = FileState::default();
            }
        }
        cx.notify();
    }

    fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        let width = flow_width_px(&self.diff_scroll);
        let before = self.shown_diff().row_heights(width);
        self.shown_diff_mut().toggle_wrap();
        let after = self.shown_diff().row_heights(width);
        keep_top(&self.diff_scroll, &before, &after);
        cx.notify();
    }

    fn toggle_whitespace(&mut self, cx: &mut Context<Self>) {
        self.diff.toggle_ignore_whitespace();
        self.reload_open_diff(cx);
        cx.notify();
    }

    fn select_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.release_source(cx) {
            return;
        }
        let Some(file) = self.detail_mut().select(index) else {
            return;
        };
        let (title, path) = (file.title.clone(), file.path.to_string());
        self.detail_mut().inspection_mut().close();
        self.dismiss_blame_card();
        self.dismiss_issue_card();
        self.sync_blame(cx);
        self.open_diff(cx);
        if self.comparing() {
            match self.range_files().and_then(|range| range.position(&title)) {
                Some(index) => self.select_compare_file(index, cx),
                None => self.scroll_to_file(&title, cx),
            }
        } else if self.diff.scope() == DiffScope::Scrolling
            && matches!(self.shown_diff_mut().reveal_file(&title), FileLocation::Row(_))
        {
            self.scroll_to_file(&title, cx);
        } else {
            self.pending_file = Some(title);
            self.load_commit_file(path, cx);
        }
        self.select_dependency_file();
        cx.notify();
    }

    fn load_diff(&mut self, sha: &str, parents: Vec<String>) {
        let short = short_oid(sha);
        self.dependencies_mut(DiffSlot::History).set_commit(sha, &parents);
        self.dismiss_dependency_card();
        self.shown_compare = None;
        self.compare_files.cancel();
        self.diff.begin(&short);
    }

    fn load_diff_with(
        &mut self,
        subject: &str,
        loading: RuntimeFuture<Vec<DiffFile>>,
        slot: DiffSlot,
        cx: &mut Context<Self>,
    ) {
        let generation = self.slot_diff_mut(slot).begin(subject);
        self.diff_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.spawn_single_flight(
            LoadKind::Diff { review: slot == DiffSlot::Review },
            copy::JOB_LOADING_DIFF,
            loading,
            cx,
            move |view, outcome, cx| view.apply_diff(generation, outcome, slot, cx),
        );
    }

    fn apply_diff(
        &mut self,
        generation: u64,
        outcome: Result<Vec<DiffFile>>,
        slot: DiffSlot,
        cx: &mut Context<Self>,
    ) {
        match self.slot_diff_mut(slot).apply(generation, outcome) {
            DiffEffect::Applied => self.after_diff_applied(slot, cx),
            DiffEffect::Failed(detail) => {
                push_note(&self.messages, copy::DIFF_LOAD_FAILED, Some(detail), cx)
            }
            DiffEffect::Stale | DiffEffect::Unchanged | DiffEffect::TooLarge => {}
        }
        cx.notify();
    }

    fn after_diff_applied(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        if slot == DiffSlot::History {
            self.show_untracked_when_tracked_empty(cx);
            if let Some(title) = self.pending_file.take() {
                self.scroll_to_file(&title, cx);
            }
        } else {
            self.local_review.select_file(self.review_diff.focused());
        }
        if !self.detail_sources_dependencies(slot) {
            self.load_dependencies(slot, cx);
        }
        let generation = self.slot_diff(slot).generation();
        self.load_images(generation, slot, cx);
        self.load_uassets(generation, slot, cx);
        self.load_sources(slot, cx);
        if slot != DiffSlot::History {
            self.refresh_review_coupling(cx);
        }
    }

    fn context_intent(
        &mut self,
        file: usize,
        gap: usize,
        intent: ContextIntent,
        cx: &mut Context<Self>,
    ) {
        let refused = match intent {
            ContextIntent::Less => self.shown_diff_mut().less_context(file, gap),
            ContextIntent::Fold | ContextIntent::FoldAll => {
                self.shown_diff_mut().fold(file, gap, intent);
                Ok(())
            }
            ContextIntent::Expand(direction) => self
                .shown_diff_mut()
                .begin_context(file, gap, direction)
                .map(|load| self.load_context(load, cx)),
        };
        if let Err(error) = refused {
            push_note(&self.messages, copy::DIFF_CONTEXT_FAILED, Some(error.to_string()), cx);
        }
        cx.notify();
    }

    fn less_all_context(&mut self, cx: &mut Context<Self>) {
        self.shown_diff_mut().less_all_context();
        cx.notify();
    }

    fn load_context(&mut self, load: ContextLoad, cx: &mut Context<Self>) {
        let loading = self.runtime.diff_context(self.shown_path(), load.request.clone());
        self.spawn_tracked(copy::JOB_LOADING_CONTEXT, loading, cx, move |view, outcome, cx| {
            view.apply_context(&load, outcome, cx)
        });
    }

    fn apply_context(
        &mut self,
        load: &ContextLoad,
        outcome: Result<Vec<DiffLine>>,
        cx: &mut Context<Self>,
    ) {
        if let DiffEffect::Failed(detail) = self.shown_diff_mut().apply_context(load, outcome) {
            push_note(&self.messages, copy::DIFF_CONTEXT_FAILED, Some(detail), cx);
        }
        cx.notify();
    }

    fn load_sources(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        let requests = self.slot_diff_mut(slot).source_requests();
        if requests.is_empty() {
            return;
        }
        let loading = self.runtime.diff_sources(self.shown_path(), requests);
        self.spawn_single_flight(
            LoadKind::Highlight { review: slot == DiffSlot::Review },
            copy::JOB_LOADING_HIGHLIGHTING,
            loading,
            cx,
            move |view, outcome, cx| {
                if let DiffEffect::Failed(detail) = view.slot_diff_mut(slot).apply_sources(outcome)
                {
                    push_note(&view.messages, copy::HIGHLIGHT_SOURCE_FAILED, Some(detail), cx);
                }
            },
        );
    }

    fn load_images(&mut self, generation: u64, slot: DiffSlot, cx: &mut Context<Self>) {
        let renderer = cx.svg_renderer();
        let wanted = self.slot_diff(slot).wanted();
        let loads = self
            .slot_diff(slot)
            .pending_images()
            .into_iter()
            .map(|image| {
                let (path, renderer) = (self.path.clone(), renderer.clone());
                let loading =
                    self.runtime.image_blob(path, image.clone(), wanted.clone(), renderer);
                (image, loading)
            })
            .collect();
        load_diff_images(
            &self.jobs,
            &self.messages,
            generation,
            loads,
            move |view: &mut Self| view.slot_diff_mut(slot),
            cx,
        );
    }

    fn load_uassets(&mut self, generation: u64, slot: DiffSlot, cx: &mut Context<Self>) {
        let loads = self
            .slot_diff(slot)
            .pending_uassets()
            .into_iter()
            .map(|(key, source)| {
                let loading = self.runtime.uasset_summary(self.path.clone(), source);
                (key, loading)
            })
            .collect();
        load_diff_uassets(
            &self.jobs,
            &self.messages,
            generation,
            loads,
            move |view: &mut Self| view.slot_diff_mut(slot),
            cx,
        );
    }

    fn reload_lfs_image(
        &mut self,
        slot: DiffSlot,
        oid: &str,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let renderer = cx.svg_renderer();
        let wanted = self.slot_diff(slot).wanted();
        let matches: Vec<PictureId> = self
            .slot_diff(slot)
            .pending_images()
            .into_iter()
            .filter(|picture| picture.oid == oid)
            .collect();
        for picture in &matches {
            self.slot_diff_mut(slot).reset_image(picture);
        }
        let loads = matches
            .into_iter()
            .map(|picture| {
                let (path, renderer) = (self.path.clone(), renderer.clone());
                let loading =
                    self.runtime.image_blob(path, picture.clone(), wanted.clone(), renderer);
                (picture, loading)
            })
            .collect();
        load_diff_images(
            &self.jobs,
            &self.messages,
            generation,
            loads,
            move |view: &mut Self| view.slot_diff_mut(slot),
            cx,
        );
    }

    fn reload_lfs_uasset(
        &mut self,
        slot: DiffSlot,
        oid: &str,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let found = self
            .slot_diff(slot)
            .pending_uassets()
            .into_iter()
            .find(|(_, blob)| blob.oid.as_deref() == Some(oid));
        let Some((key, source)) = found else {
            return;
        };
        self.slot_diff_mut(slot).reset_uasset(&key);
        let loading = self.runtime.uasset_summary(self.path.clone(), source);
        load_diff_uassets(
            &self.jobs,
            &self.messages,
            generation,
            vec![(key, loading)],
            move |view: &mut Self| view.slot_diff_mut(slot),
            cx,
        );
    }

    fn apply_lfs_download(
        &mut self,
        slot: DiffSlot,
        oid: &str,
        preview: LfsPreviewUse,
        size: u64,
        cx: &mut Context<Self>,
    ) {
        let generation = self.slot_diff(slot).generation();
        match preview {
            LfsPreviewUse::Image => self.reload_lfs_image(slot, oid, generation, cx),
            LfsPreviewUse::Uasset => self.reload_lfs_uasset(slot, oid, generation, cx),
            LfsPreviewUse::Text => {
                if self.slot_diff_mut(slot).mark_lfs_found(oid, size) {
                    self.reload_lfs_text(slot, cx);
                }
            }
        }
    }

    fn start_lfs_download(
        &mut self,
        slot: DiffSlot,
        target: LfsDownloadTarget,
        cx: &mut Context<Self>,
    ) {
        if self.slot_diff(slot).is_downloading_lfs(&target.oid) {
            return;
        }
        self.slot_diff_mut(slot).set_downloading_lfs(target.oid.clone(), true);
        cx.notify();
        let cancelled = Arc::new(AtomicBool::new(false));
        let canceller: JobCanceller = {
            let cancelled = Arc::clone(&cancelled);
            Rc::new(move |_id: u64, _cx: &mut App| {
                cancelled.store(true, std::sync::atomic::Ordering::SeqCst)
            })
        };
        let request = LfsDownloadRequest {
            blob_oid: target.oid.clone(),
            remote_name: None,
            preview: target.preview,
        };
        let loading = self.runtime.download_lfs_object(self.path.clone(), request, cancelled);
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        let oid = target.oid.clone();
        let preview = target.preview;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track_cancellable(
                &jobs,
                &messages,
                copy::LFS_DOWNLOAD_JOB_LABEL,
                canceller,
                loading,
                cx,
            )
            .await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                view.slot_diff_mut(slot).set_downloading_lfs(oid.clone(), false);
                match outcome {
                    Ok(result) => view.apply_lfs_download(slot, &oid, preview, result.size, cx),
                    Err(error) if crate::jobs::is_cancelled(&error) => {}
                    Err(error) => {
                        let key = MessageKey::bare(
                            format!("lfs-download:{oid}"),
                            MessageKind::LfsDownloadFailed,
                        );
                        view.messages.update(cx, |messages, cx| {
                            messages.push_keyed(
                                key,
                                copy::LFS_DOWNLOAD_FAILED,
                                Some(error.to_string()),
                                cx,
                            )
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_loaded_file(&mut self, title: &str, cx: &mut Context<Self>) {
        self.scroll_to_file(title, cx);
        self.load_sources(self.shown_slot(), cx);
    }

    fn scroll_to_file(&mut self, title: &str, cx: &mut Context<Self>) {
        match self.shown_diff_mut().reveal_file(title) {
            FileLocation::Row(row) => {
                let heights = self.shown_diff().row_heights(flow_width_px(&self.diff_scroll));
                jump_to_row(&self.diff_scroll, &heights, row)
            }
            FileLocation::Pending => {}
            FileLocation::Missing => {
                push_note(&self.messages, copy::DETAIL_FILE_NOT_IN_DIFF, Some(title.to_owned()), cx)
            }
        }
    }

    fn load_working(&mut self, target: WorkingTarget, cx: &mut Context<Self>) {
        if self.coalesced(LoadKind::Working) {
            return;
        }
        let (generation, path, lane) = match target {
            WorkingTarget::Current => {
                (self.working.begin(), self.path.clone(), JobLane::Interactive)
            }
            WorkingTarget::Inspected => {
                (self.inspected_working.begin(), self.shown_path(), JobLane::Background)
            }
        };
        let request = std::mem::replace(&mut self.status_request, StatusRequest::Passive);
        let loading = self.runtime.status(path, lane, request);
        self.spawn_single_flight(
            LoadKind::Working,
            copy::JOB_LOADING_WORKING,
            loading,
            cx,
            move |view, outcome, cx| view.apply_working(generation, target, outcome, cx),
        );
    }

    fn load_working_stats(
        &mut self,
        generation: u64,
        target: WorkingTarget,
        cx: &mut Context<Self>,
    ) {
        if self.coalesced(LoadKind::Stats) {
            return;
        }
        let path = match target {
            WorkingTarget::Current => self.path.clone(),
            WorkingTarget::Inspected => self.shown_path(),
        };
        let staged = self.runtime.diff_stats(path.clone(), DiffTarget::IndexToHead, Vec::new());
        let unstaged =
            self.runtime.diff_stats(path.clone(), DiffTarget::WorkdirToIndex, Vec::new());
        let loading = both_started(staged, unstaged);
        self.spawn_single_flight(
            LoadKind::Stats,
            copy::JOB_LOADING_STATS,
            loading,
            cx,
            move |view, outcome, cx| {
                let outcomes = match outcome {
                    Ok((Err(error), Err(_))) | Err(error) => [Err(error.clone()), Err(error)],
                    Ok((staged, unstaged)) => [staged, unstaged],
                };
                view.apply_working_stats(generation, target, &path, outcomes, cx);
                cx.notify();
            },
        );
    }

    fn apply_working_stats(
        &mut self,
        generation: u64,
        target: WorkingTarget,
        path: &Path,
        outcomes: [Result<Vec<shared_types::DiffFileStats>>; 2],
        cx: &mut Context<Self>,
    ) {
        let group = format!("{}{WORKING_STATS_GROUP_SUFFIX}", path.display());
        let total = outcomes.len();
        let mut applied = 0;
        let diffs = [DiffTarget::IndexToHead, DiffTarget::WorkdirToIndex];
        for (diff, outcome) in diffs.into_iter().zip(outcomes) {
            match self.working_model_mut(target).apply_stats(generation, &diff, outcome) {
                WorkingEffect::Applied => applied += 1,
                WorkingEffect::Failed(error) => {
                    let key = MessageKey {
                        group: group.clone(),
                        kind: MessageKind::WorkingStatsFailed,
                        code: None,
                    };
                    let repository = Some(self.repository_label.clone());
                    self.messages.update(cx, |messages, cx| {
                        messages.push_keyed_in(
                            key,
                            MessageSeverity::Error,
                            repository,
                            copy::DETAIL_STATS_FAILED,
                            Some(error.to_string()),
                            cx,
                        )
                    });
                }
                _ => {}
            }
        }
        if applied == total {
            self.messages.update(cx, |messages, cx| messages.dismiss_group(&group, cx));
        }
    }

    fn apply_working(
        &mut self,
        generation: u64,
        target: WorkingTarget,
        outcome: Result<RepositoryStatus>,
        cx: &mut Context<Self>,
    ) {
        let path = match target {
            WorkingTarget::Current => self.path.clone(),
            WorkingTarget::Inspected => self.shown_path(),
        };
        let path_text = path.display().to_string();
        let previous_head = (target == WorkingTarget::Current)
            .then(|| self.working.head_sha().map(str::to_owned))
            .flatten();
        let summary_for_preview = (target == WorkingTarget::Current)
            .then(|| outcome.as_ref().ok().map(open_summary_from_status))
            .flatten();
        match self.working_model_mut(target).apply(generation, outcome) {
            WorkingEffect::Failed(error) => {
                let failure = WorktreeFailure::classify(&error);
                if let Some(reason) = failure.unavailable_reason() {
                    self.working_model_mut(target).mark_unavailable(reason);
                }
                let repository = self.repository_label.clone();
                self.messages.update(cx, |messages, cx| {
                    messages.report_worktree_status(repository, &path_text, &failure, cx)
                });
            }
            WorkingEffect::Applied => {
                if target == WorkingTarget::Inspected
                    && let Some(counts) = self.inspected_working.change_counts()
                {
                    self.worktree_counts.insert(path_text.clone(), WorktreeReadout::Counts(counts));
                }
                if target == WorkingTarget::Inspected {
                    self.select_first_inspected(cx);
                }
                self.dismiss_worktree_messages(&[path_text], cx);
                self.load_working_stats(generation, target, cx);
                if target == WorkingTarget::Current {
                    self.expect_head_move(previous_head, cx);
                    self.refresh_coupling(cx);
                    self.load_ownership_gaps(cx);
                    if let Some(summary) = summary_for_preview {
                        self.save_open_summary(summary, cx);
                    }
                }
                self.refresh_amend_notices(cx);
            }
            WorkingEffect::Unavailable => self.dismiss_worktree_messages(&[path_text], cx),
            WorkingEffect::Stale => return,
        }
        self.sync_graph_worktrees();
        cx.notify();
    }

    fn expect_head_move(&mut self, previous: Option<String>, cx: &mut Context<Self>) {
        let moved = previous.filter(|previous| {
            self.working.head_sha() != Some(previous.as_str())
                && self.graph_selected.as_deref() == Some(previous.as_str())
        });
        self.head_follow = moved.or(self.head_follow.take());
        self.follow_head(cx);
    }

    fn follow_head(&mut self, cx: &mut Context<Self>) {
        let Some(previous) = self.head_follow.take() else {
            return;
        };
        let Some(head) = self.working.head_sha().map(str::to_owned) else {
            return;
        };
        if self.graph_selected.as_deref() != Some(previous.as_str()) {
            return;
        }
        match self.graph.detail(&head).map(|(node, _)| node.parents.clone()) {
            Some(parents) if self.graph.detail(&previous).is_some() => {
                let shown = self.selected_anchor();
                if self.select_commit(&head, parents, SelectionGesture::Replace, cx)
                    && let Some(anchor) = shown
                {
                    self.shift_to_anchor(&ScrollAnchor { sha: head, row: anchor.row });
                }
            }
            Some(_) => {}
            None => self.head_follow = Some(previous),
        }
    }

    fn graph_worktrees(&self) -> Vec<WorktreeRowView> {
        let listing = match &self.state {
            RepositoryState::Ready(data) => match &data.worktrees {
                Listing::Listed(worktrees) => worktrees.as_slice(),
                _ => &[],
            },
            _ => &[],
        };
        worktree_rows(&self.path, self.working.change_counts(), listing, &self.worktree_counts)
    }

    fn sync_graph_worktrees(&mut self) {
        let anchor = self.held_anchor();
        self.graph.set_wip(self.graph_worktrees());
        if let Some(anchor) = anchor {
            self.shift_to_anchor(&anchor);
        }
        if let Some(anchor) = &mut self.scroll_anchor
            && let Some(row) = self.graph.display_index(&anchor.sha)
        {
            anchor.row = row;
        }
    }

    fn report_unavailable_worktrees(&mut self, rows: &[WorktreeRowView], cx: &mut Context<Self>) {
        let mut groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for row in rows {
            if let WorktreeReadout::Unavailable(Some(reason)) = row.readout {
                groups.entry(worktree_unavailable_line(reason)).or_default().push(row.path.clone());
            }
        }
        let scope = self.path.display().to_string();
        let repository = self.repository_label.clone();
        self.messages.update(cx, |messages, cx| {
            messages.report_worktrees_unavailable(&scope, repository, &groups, cx);
        });
    }

    fn load_worktree_counts(&mut self, worktrees: &[Worktree], cx: &mut Context<Self>) {
        let targets = worktree_status_targets(&self.path, worktrees);
        self.worktree_counts.retain(|path, _| targets.contains(path));
        let departed = self.worktree_health.retarget(&targets);
        self.dismiss_worktree_messages(&departed, cx);
        let rows = worktree_rows(&self.path, None, worktrees, &self.worktree_counts);
        self.report_unavailable_worktrees(&rows, cx);
        let pending = targets
            .into_iter()
            .filter(|path| self.worktree_health.begin_read(path))
            .collect::<Vec<_>>();
        self.worktree_queue.extend(pending);
        self.pump_worktree_reads(cx);
    }

    fn forget_worktree_reads(&mut self, cx: &mut Context<Self>) {
        self.worktree_queue.clear();
        let mut departed = self.worktree_health.reset();
        departed.push(self.path.display().to_string());
        self.dismiss_worktree_messages(&departed, cx);
    }

    pub fn retire_worktree_messages(&mut self, cx: &mut Context<Self>) {
        self.cancel_all_flights(cx);
        self.forget_worktree_reads(cx);
        let shown = [self.shown_path().display().to_string()];
        self.dismiss_worktree_messages(&shown, cx);
        self.report_unavailable_worktrees(&[], cx);
    }

    fn dismiss_worktree_messages(&mut self, paths: &[String], cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            for path in paths {
                messages.dismiss_worktree_status(path, cx);
            }
        });
    }

    fn pump_worktree_reads(&mut self, cx: &mut Context<Self>) {
        if self.coalesced(LoadKind::WorktreeStatus) {
            return;
        }
        let mut batch = Vec::new();
        while batch.len() < WORKTREE_STATUS_BATCH_PATHS {
            let Some(path) = self.worktree_queue.pop_front() else {
                break;
            };
            if !self.worktree_health.is_target(&path) {
                self.worktree_health.finish_read(&path);
            } else if !batch.contains(&path) {
                batch.push(path);
            }
        }
        if batch.is_empty() {
            return;
        }
        let loading = self.runtime.worktree_states(self.path.clone(), batch.clone());
        self.spawn_single_flight(
            LoadKind::WorktreeStatus,
            copy::JOB_LOADING_WORKTREE_STATUS,
            loading,
            cx,
            move |view, outcome, cx| view.apply_worktree_states(batch, outcome, cx),
        );
    }

    fn apply_worktree_states(
        &mut self,
        batch: Vec<String>,
        outcome: Result<Vec<WorktreeStateRead>>,
        cx: &mut Context<Self>,
    ) {
        batch.iter().for_each(|path| self.worktree_health.finish_read(path));
        self.pump_worktree_reads(cx);
        let paired = outcome.and_then(|reads| {
            if reads.len() == batch.len() {
                Ok(batch.iter().cloned().zip(reads).collect::<Vec<_>>())
            } else {
                Err(Error::Validation { reason: copy::WORKTREE_STATE_MISMATCH.to_owned() })
            }
        });
        let outcomes = match paired {
            Ok(reads) => reads
                .into_iter()
                .map(|(path, read)| (path, WorktreeFailure::of_read(read)))
                .collect(),
            Err(error) if is_superseded(&error) && !is_scheduler_shutdown(&error) => {
                let requeued =
                    batch.into_iter().filter(|path| self.worktree_health.is_target(path)).collect();
                self.retry_worktree_statuses(requeued, cx);
                return;
            }
            Err(error) if is_cancelled(&error) => return,
            Err(error) => {
                let failure = WorktreeFailure::classify(&error);
                batch.into_iter().map(|path| (path, Err(failure.clone()))).collect()
            }
        };
        self.apply_worktree_outcomes(outcomes, cx);
    }

    fn apply_worktree_outcomes(
        &mut self,
        outcomes: Vec<(String, std::result::Result<RepositoryStatus, WorktreeFailure>)>,
        cx: &mut Context<Self>,
    ) {
        let (mut failed, mut reported) = (Vec::new(), Vec::new());
        for (path, outcome) in outcomes {
            if !self.worktree_health.is_target(&path) {
                continue;
            }
            let failure = match outcome {
                Ok(status) => {
                    let readout = WorktreeReadout::Counts(ChangeCounts::of_status(&status));
                    self.worktree_counts.insert(path.clone(), readout);
                    self.worktree_health.recovered(&path);
                    self.dismiss_worktree_messages(std::slice::from_ref(&path), cx);
                    continue;
                }
                Err(failure) => failure,
            };
            let retryable = failure != WorktreeFailure::EndpointUnsupported;
            let reason = failure.unavailable_reason();
            if let Some(reason) = reason.filter(|_| self.inspects(Path::new(&path))) {
                self.inspected_working.mark_unavailable(reason);
            }
            let readout = WorktreeReadout::Unavailable(reason.map(WorktreeUnavailableReason::from));
            self.worktree_counts.insert(path.clone(), readout);
            if reason.is_none() && !reported.contains(&failure) {
                let repository = self.repository_label.clone();
                self.messages.update(cx, |messages, cx| {
                    messages.report_worktree_status(repository, &path, &failure, cx)
                });
                reported.push(failure);
            }
            if retryable {
                failed.push(path);
            }
        }
        let rows = self.graph_worktrees();
        self.report_unavailable_worktrees(&rows, cx);
        self.sync_graph_worktrees();
        self.retry_worktree_statuses(failed, cx);
        cx.notify();
    }

    fn retry_worktree_statuses(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        for (delay, tickets) in self.worktree_health.failed_all(paths) {
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(delay).await;
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| view.retry_worktrees_due(tickets, cx));
                }
            })
            .detach();
        }
    }

    fn retry_worktrees_due(&mut self, tickets: Vec<(String, u64)>, cx: &mut Context<Self>) {
        let due = tickets
            .into_iter()
            .filter(|(path, token)| {
                self.worktree_health.retry_due(path, *token)
                    && self.worktree_health.begin_read(path)
            })
            .map(|(path, _)| path)
            .collect::<Vec<_>>();
        self.worktree_queue.extend(due);
        self.pump_worktree_reads(cx);
    }

    fn reread_worktrees<'a>(
        &mut self,
        paths: impl Iterator<Item = &'a str>,
        cx: &mut Context<Self>,
    ) {
        for path in paths {
            if self.worktree_health.is_target(path)
                && !self.worktree_queue.iter().any(|queued| queued == path)
            {
                self.worktree_health.begin_read(path);
                self.worktree_queue.push_back(path.to_owned());
            }
        }
        self.pump_worktree_reads(cx);
    }

    fn load_identity(&mut self, cx: &mut Context<Self>) {
        if self.coalesced(LoadKind::Identity) {
            return;
        }
        let loading = self.runtime.commit_identity(self.path.clone());
        self.spawn_single_flight(
            LoadKind::Identity,
            copy::JOB_LOADING_IDENTITY,
            loading,
            cx,
            move |view, outcome, cx| view.apply_identity(outcome, cx),
        );
    }

    fn apply_identity(&mut self, outcome: Result<Option<CommitIdentity>>, cx: &mut Context<Self>) {
        match outcome {
            Ok(identity) => self.identity = identity,
            Err(error) => push_failure(&self.messages, copy::IDENTITY_LOAD_FAILED, &error, cx),
        }
    }

    fn load_commit_prefix(&mut self, cx: &mut Context<Self>) {
        let generation = self.insight_loads.begin();
        let message =
            Some(self.composer.commit_summary().trim().to_owned()).filter(|text| !text.is_empty());
        let delay =
            if message.is_some() { theme::MESSAGE_INSIGHTS_DEBOUNCE } else { Duration::ZERO };
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.read_commit_prefix(generation, message, cx));
            }
        })
        .detach();
    }

    fn read_commit_prefix(
        &mut self,
        generation: u64,
        message: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.insight_loads.admits(generation) {
            return;
        }
        let loading = self.runtime.message_insights(self.path.clone(), message);
        self.spawn_single_flight(
            LoadKind::MessageInsights,
            copy::JOB_LOADING_MESSAGE_INSIGHTS,
            loading,
            cx,
            move |view, outcome, cx| view.apply_commit_prefix(generation, outcome, cx),
        );
    }

    fn apply_commit_prefix(
        &mut self,
        generation: u64,
        outcome: Result<MessageInsights>,
        cx: &mut Context<Self>,
    ) {
        if !self.insight_loads.admits(generation) {
            return;
        }
        self.commit_prefix = None;
        match outcome {
            Ok(insights) => {
                self.commit_prefix = commit_prefix(&insights);
                self.sync_notices(
                    MESSAGE_INSIGHTS_NOTICE_GROUP,
                    MessageKind::MessageInsightsNotice,
                    &message_notices(&insights),
                    cx,
                );
            }
            Err(error) => {
                self.sync_notices(
                    MESSAGE_INSIGHTS_NOTICE_GROUP,
                    MessageKind::MessageInsightsNotice,
                    &[],
                    cx,
                );
                self.report_operation_error(copy::MESSAGE_INSIGHTS_FAILED, &error, cx);
            }
        }
        cx.notify();
    }

    fn apply_suggestion(&mut self, cx: &mut Context<Self>) {
        if let Some(prefix) = &self.commit_prefix {
            self.composer.apply_prefix(prefix);
            self.composer_focus = Some(ComposerField::Summary);
            cx.notify();
        }
    }

    fn select_working(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.release_source(cx) {
            return;
        }
        let Some(row) = self.shown_mut().select(index) else {
            return;
        };
        let side = row.group;
        let title = row.entry.title.clone();
        self.supersede_reveal();
        self.open_diff(cx);
        self.pending_file = Some(title);
        self.clear_selection();
        self.load_working_diff(side, cx);
        self.select_dependency_file();
        cx.notify();
    }

    fn working_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(PullRequestKey::Move(movement)) = self.working_keys.resolve(&event.keystroke)
        else {
            return;
        };
        if let Some(index) = self.shown().move_target(movement) {
            self.select_working(index, cx);
            if self.shown().is_selected(index)
                && let Some((slot, position)) = self.shown().section_position(index)
            {
                reveal_row(&self.working_scrolls[slot], position, theme::COMMIT_ROW_HEIGHT_PX);
            }
            cx.stop_propagation();
        }
    }

    fn enter_working_side(&mut self, side: WorkingGroup) {
        self.working_side = Some(side);
        self.pending_discard = None;
        self.source.close_unless_dirty();
        match side {
            WorkingGroup::Unstaged | WorkingGroup::Untracked => {
                self.dependencies_mut(DiffSlot::History).set_working()
            }
            WorkingGroup::Staged | WorkingGroup::Conflicted => {
                self.dependencies_mut(DiffSlot::History).clear()
            }
        }
    }

    fn scoped_working_diff(&self, side: WorkingGroup) -> RuntimeFuture<Vec<DiffFile>> {
        let selected = self.shown().selected_path().or_else(|| self.diff.focused_path());
        self.scoped_diff(self.shown_path(), side.diff_target(), selected.map(str::to_owned))
    }

    fn scoped_diff(
        &self,
        path: PathBuf,
        target: DiffTarget,
        file: Option<String>,
    ) -> RuntimeFuture<Vec<DiffFile>> {
        let live = matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead);
        let ignore_whitespace = self.diff.ignore_whitespace() && !live;
        let read = diff_read(self.diff.scope(), file);
        self.runtime.scoped_diff(path, target, read, ignore_whitespace)
    }

    pub fn set_diff_scope(&mut self, scope: DiffScope, cx: &mut Context<Self>) {
        if self.diff.scope() != scope {
            self.diff.set_scope(scope);
            self.review_diff.set_scope(scope);
            self.local_review.select_file(self.review_diff.focused());
            self.reload_open_diff(cx);
        }
    }

    fn reload_open_diff(&mut self, cx: &mut Context<Self>) {
        if self.range_files().is_some() {
            if let Some(index) = self.compare_file {
                self.select_compare_file(index, cx);
            }
        } else if self.diff.reloads_in_place() {
            if let Some(side) = self.working_side {
                self.refresh_working_diff(side, cx);
            }
        } else if !self.comparing()
            && let Some((path, _)) = self.revision_file()
        {
            self.load_commit_file(path, cx);
        }
    }

    fn load_working_diff(&mut self, side: WorkingGroup, cx: &mut Context<Self>) {
        self.enter_working_side(side);
        let generation = self.diff.begin(copy::WORKING_DIFF_SUBJECT);
        self.diff_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        let loading = self.scoped_working_diff(side);
        self.spawn_single_flight(
            LoadKind::Diff { review: false },
            copy::JOB_LOADING_WORKING_DIFF,
            loading,
            cx,
            move |view, outcome, cx| view.apply_diff(generation, outcome, DiffSlot::History, cx),
        );
    }

    fn toggle_working(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(plan) = self.shown_mut().toggle(index) {
            self.run_mutation(plan, None, cx);
        }
    }

    fn bulk_working(&mut self, group: WorkingGroup, cx: &mut Context<Self>) {
        if let Some(plan) = self.shown_mut().bulk(group) {
            self.run_mutation(plan, None, cx);
        }
    }

    fn release_source(&mut self, cx: &mut Context<Self>) -> bool {
        let released = self.source.close_unless_dirty();
        if !released {
            push_note(&self.messages, copy::SOURCE_UNSAVED_EDIT, None, cx);
        }
        released
    }

    fn run_mutation(
        &mut self,
        plan: WorkingMutation,
        action: Option<ComposerAction>,
        cx: &mut Context<Self>,
    ) {
        if !self.release_source(cx) {
            return;
        }
        if let Some(plan) = self.shown_mut().start(plan, action.is_some()) {
            self.spawn_mutation(plan, action, cx);
        }
    }

    fn spawn_mutation(
        &mut self,
        plan: WorkingMutation,
        action: Option<ComposerAction>,
        cx: &mut Context<Self>,
    ) {
        let WorkingMutation { job, failure, operations, follow } = plan;
        if let Some((group, _)) = &follow
            && self.working_side.is_some_and(|current| current != *group)
        {
            self.enter_working_side(*group);
        }
        let target = self.working_target();
        let path = self.shown_path();
        let retry_operations = operations.clone();
        let running = self.runtime.mutate_all(path.clone(), operations);
        self.spawn_tracked(job, running, cx, move |view, outcome, cx| {
            view.load_undo_steps(cx);
            let current = target == WorkingTarget::Current || view.inspects(&path);
            if current {
                view.working_model_mut(target).finish();
            }
            match outcome {
                Ok(results) => {
                    view.report_stage_warnings(&results, cx);
                    if let Some(capture) = discard_capture(&results) {
                        view.announce_discard(
                            discard_summary(&retry_operations).text(),
                            &capture,
                            path.clone(),
                            cx,
                        );
                    }
                    view.finish_mutation(action, path, cx);
                }
                Err(error) => {
                    let prompt = save_required_mutation(
                        &error,
                        job,
                        failure,
                        &retry_operations,
                        follow,
                        path.clone(),
                    );
                    match (current || action.is_some(), prompt) {
                        (true, Some(prompt)) if view.discard_prompt.is_none() => {
                            view.open_discard_prompt(prompt, cx)
                        }
                        (true, _) => view.fail_mutation(failure, action, error, cx),
                        (false, Some(_)) => view.fail_mutation(failure, action, error, cx),
                        (false, None) => {}
                    }
                }
            }
        });
    }

    fn report_stage_warnings(&mut self, results: &[MutationResult], cx: &mut Context<Self>) {
        let lines: Vec<String> = results
            .iter()
            .filter_map(|result| match result {
                MutationResult::StagePathspec(outcome) => Some(&outcome.warnings),
                _ => None,
            })
            .flatten()
            .map(|warning| match warning {
                StagePathspecWarning::EmbeddedRepository { path } => path.clone(),
            })
            .collect();
        if !lines.is_empty() {
            self.messages.update(cx, |messages, cx| {
                messages.push_lines(
                    MessageSeverity::Warning,
                    copy::STAGE_EMBEDDED_REPOSITORY,
                    &lines,
                    cx,
                )
            });
        }
    }

    fn finish_mutation(
        &mut self,
        action: Option<ComposerAction>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        match action {
            Some(action) => {
                self.composer.reset_commit();
                self.reload(cx);
                if self.inspects(&path) {
                    self.load_working(WorkingTarget::Inspected, cx);
                }
                if action == ComposerAction::CommitAndPush {
                    self.push_committed(path, cx);
                }
            }
            None if self.shown_path() == path => self.refresh_working(cx),
            None => {}
        }
        cx.notify();
    }

    fn toolbar_action(&mut self, action: ToolbarAction, cx: &mut Context<Self>) {
        match action {
            ToolbarAction::Refresh => {
                self.status_request = StatusRequest::Explicit;
                self.reload(cx);
                self.load_attached_tracker_bindings(true, cx);
                self.resolve_picture_origin(cx);
            }
            ToolbarAction::Commit => self.focus_commit(cx),
            ToolbarAction::Branch => self.toggle_branch_form(cx),
            ToolbarAction::Settings => self.settings_action(
                RepositorySettingsAction::Select(RepositorySettingsTab::General),
                cx,
            ),
        }
    }

    pub fn open_branch_form(&mut self, cx: &mut Context<Self>) {
        let target = self.graph_selected.clone().or_else(|| match &self.state {
            RepositoryState::Ready(data) => data.head_oid(&self.path),
            _ => None,
        });
        self.open_branch_form_at(target, cx);
    }

    fn open_branch_form_at(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        let Some((sha, row)) = target.and_then(|sha| {
            let row = self.graph.display_index(&sha)?;
            Some((sha, row))
        }) else {
            self.refuse_management(copy::BRANCH_TARGET_UNAVAILABLE, cx);
            return;
        };
        if !self.close_panels(cx) {
            return;
        }
        self.switcher_menu = None;
        self.show_subview(RepositorySubview::History, cx);
        reveal_row(&self.graph_scroll, row, theme::COMMIT_ROW_HEIGHT_PX);
        self.management.open_branch_form(sha);
        cx.notify();
    }

    fn toggle_branch_form(&mut self, cx: &mut Context<Self>) {
        if self.management.branch_form_open() {
            self.management.close_branch_form();
            cx.notify();
        } else {
            self.open_branch_form(cx);
        }
    }

    fn focus_commit(&mut self, cx: &mut Context<Self>) {
        if !self.close_panels(cx) {
            return;
        }
        self.switcher_menu = None;
        self.show_subview(RepositorySubview::History, cx);
        self.clear_selection();
        self.close_inspection();
        self.composer_focus = Some(ComposerField::Summary);
    }

    fn menu_action(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        match action {
            MenuAction::Toggle(menu) => {
                self.switcher_menu = None;
                self.views_menu_open = false;
                self.commands.close();
                self.management.close_branch_form();
                self.toolbar_menu = (self.toolbar_menu != Some(menu)).then_some(menu)
            }
            MenuAction::Dismiss => {
                self.toolbar_menu = None;
                self.management.close_branch_form();
            }
            MenuAction::Pick(choice) => {
                self.toolbar_menu = None;
                match choice {
                    MenuChoice::Operation(action) => self.operation_action(action, cx),
                    MenuChoice::Command(action) => self.command_action(action, cx),
                    MenuChoice::BranchForm => self.toggle_branch_form(cx),
                    MenuChoice::CompareWithCurrent => {
                        self.compare_with_head(self.graph_selected.clone(), cx)
                    }
                }
            }
        }
        cx.notify();
    }

    fn toggle_switcher(&mut self, menu: SwitcherMenu, cx: &mut Context<Self>) {
        self.toolbar_menu = None;
        self.views_menu_open = false;
        self.management.close_branch_form();
        self.switcher_search.clear();
        self.switcher_menu = (self.switcher_menu != Some(menu)).then_some(menu);
        self.search_focus_pending = self.switcher_menu.map(|_| SWITCHER_SEARCH_ID);
        cx.notify();
    }

    fn switcher_open(&self, menu: SwitcherMenu) -> bool {
        self.switcher_menu == Some(menu)
    }

    fn dismiss_switcher(&mut self, cx: &mut Context<Self>) {
        self.switcher_menu = None;
        cx.notify();
    }

    fn switcher_trigger(
        &self,
        (menu, enabled): (SwitcherMenu, bool),
        switcher: Switcher,
        panel: Option<SwitcherPanel>,
        align: DropdownAlign,
        width_px: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let focus = self.toolbar_focus.handle(&switcher.id, cx);
        let on_click = press_if(
            enabled,
            cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_switcher(menu, cx)),
        );
        switcher_dropdown(
            switcher.id.clone(),
            switcher_button(switcher, &focus, on_click),
            panel,
            align,
            width_px,
            cx.listener(|this, _, _, cx| this.dismiss_switcher(cx)),
        )
    }

    fn switcher_click(
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> ClickHandler {
        Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.switcher_menu = None;
            pick(this, cx);
            cx.notify();
        }))
    }

    fn footer_row(id: &'static str, label: &'static str, on_click: ClickHandler) -> AnyElement {
        div()
            .debug_selector(|| id.to_owned())
            .child(menu_row(id, label, false, Some(on_click)))
            .into_any_element()
    }

    fn switcher_footer(&self, menu: SwitcherMenu, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match menu {
            SwitcherMenu::Repository => vec![
                Self::footer_row(
                    REPOSITORY_OPEN_ID,
                    copy::OPEN_REPOSITORY,
                    Self::switcher_click(cx, |_, cx| cx.emit(RepositoryEvent::PickRepository)),
                ),
                Self::footer_row(
                    REPOSITORY_DASHBOARD_ID,
                    copy::TAB_DASHBOARD,
                    Self::switcher_click(cx, |_, cx| cx.emit(RepositoryEvent::Closed)),
                ),
            ],
            SwitcherMenu::Branch => {
                let note = if self.ref_mutations > 0 {
                    copy::BRANCH_SWITCHER_SWITCHING
                } else {
                    copy::BRANCH_SWITCHER_HINT
                };
                vec![div().px_3().py_1().child(muted_text(note)).into_any_element()]
            }
            SwitcherMenu::Remotes => Vec::new(),
        }
    }

    fn switcher_panel(&self, menu: SwitcherMenu, cx: &mut Context<Self>) -> SwitcherPanel {
        let spec = switcher_spec(menu);
        let entries = self.switcher_entries(menu);
        let active = self.switcher_search.active(entries.len());
        let rows = entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                let SwitcherEntry { glyph, title, detail, tooltip, meta, pick } = entry;
                choice_row(SwitcherChoice {
                    id: switcher_item_id(&spec.trigger.into(), index),
                    leading: Some(
                        icon_sized(glyph, IconSize::Branch, theme::palette().text_muted)
                            .into_any_element(),
                    ),
                    title,
                    detail,
                    tooltip,
                    meta: meta.map(SharedString::from),
                    highlighted: active == Some(index),
                    on_click: Self::switcher_click(cx, move |this, cx| this.choose(&pick, cx)),
                })
            })
            .collect();
        let search = self.search_field(SWITCHER_SEARCH_ID).into_any_element();
        SwitcherPanel {
            title: Some(spec.title),
            search: Some(search),
            rows,
            empty: spec.empty,
            footer: self.switcher_footer(menu, cx),
        }
    }

    fn switcher_entries(&self, menu: SwitcherMenu) -> Vec<SwitcherEntry> {
        let term = self.switcher_search.query().trim().to_lowercase();
        match (menu, &self.state) {
            (SwitcherMenu::Repository, _) => self.repository_entries(&term),
            (SwitcherMenu::Branch, RepositoryState::Ready(_)) => self.branch_entries(&term),
            (SwitcherMenu::Remotes, RepositoryState::Ready(data)) => data
                .remotes
                .iter()
                .filter(|remote| term_matches(&term, &[remote.name.as_str()]))
                .map(|remote| SwitcherEntry {
                    glyph: IconName::Server,
                    title: remote.name.clone().into(),
                    detail: None,
                    tooltip: remote.name.clone().into(),
                    meta: None,
                    pick: SwitcherPick::Remote,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn repository_entries(&self, term: &str) -> Vec<SwitcherEntry> {
        let current = self.path.to_string_lossy();
        self.recents
            .iter()
            .filter(|row| {
                term_matches(
                    term,
                    &[row.title.as_str(), row.display_path.as_str(), row.path.as_str()],
                )
            })
            .map(|row| SwitcherEntry {
                glyph: IconName::Folder,
                title: row.title.clone().into(),
                detail: Some(row.display_path.clone().into()),
                tooltip: copy::repository_switcher_tooltip(&row.title, &row.display_path).into(),
                meta: (row.path == current).then_some(copy::GRAPH_REF_MENU_CURRENT),
                pick: SwitcherPick::Repository(row.path.clone()),
            })
            .collect()
    }

    fn branch_entries(&self, term: &str) -> Vec<SwitcherEntry> {
        let mut local: Vec<_> = self
            .graph
            .refs()
            .filter(|entry| entry.kind == RefRowKind::LocalBranch)
            .filter(|entry| term_matches(term, &[entry.name.as_str()]))
            .cloned()
            .collect();
        local.sort_by(|a, b| b.current().cmp(&a.current()).then_with(|| a.name.cmp(&b.name)));
        local
            .into_iter()
            .map(|entry| {
                let occupied = entry.worktree.clone().filter(|_| !entry.current());
                let meta = match entry.action {
                    _ if entry.current() => Some(copy::GRAPH_REF_MENU_CURRENT),
                    GraphRefAction::Switch => Some(copy::SWITCHER_CHECKOUT),
                    GraphRefAction::OpenWorktree => Some(copy::GRAPH_REF_MENU_OPEN_WORKTREE),
                    GraphRefAction::None => None,
                };
                let (glyph, tooltip): (IconName, SharedString) = match &occupied {
                    Some(path) => (
                        IconName::FolderTree,
                        copy::worktree_choice_tooltip(&entry.name, path).into(),
                    ),
                    None => (IconName::GitBranch, entry.name.clone().into()),
                };
                SwitcherEntry {
                    glyph,
                    title: entry.name.clone().into(),
                    detail: occupied.map(SharedString::from),
                    tooltip,
                    meta,
                    pick: SwitcherPick::Branch(entry),
                }
            })
            .collect()
    }

    fn choose(&mut self, pick: &SwitcherPick, cx: &mut Context<Self>) {
        match pick {
            SwitcherPick::Repository(path) if *path != self.path.to_string_lossy() => {
                cx.emit(RepositoryEvent::OpenRecent(path.clone()))
            }
            SwitcherPick::Repository(_) => {}
            SwitcherPick::Branch(entry) => self.switch_from_switcher(entry, cx),
            SwitcherPick::Remote => self.settings_action(
                RepositorySettingsAction::Select(RepositorySettingsTab::General),
                cx,
            ),
        }
    }

    fn key_context(&self, window: &Window, cx: &App) -> KeyContext {
        let mut context = KeyContext::default();
        context.add(REPOSITORY_CONTEXT);
        if self.switcher_menu.is_some() {
            context.add(TEXT_FIELD_CONTEXT);
        }
        if self.switcher_menu.is_some() || self.pull_request_search_focused(window, cx) {
            context.add(TAB_OWNER_CONTEXT);
        }
        context
    }

    fn switcher_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.switcher_menu else {
            return false;
        };
        match keystroke.key.as_str() {
            KEY_ENTER => self.switcher_enter(menu, cx),
            KEY_TAB => {}
            _ => return false,
        }
        cx.notify();
        true
    }

    fn step_list(&mut self, step: PaletteStep, cx: &mut Context<Self>) {
        if let Some(menu) = self.switcher_menu {
            let count = self.switcher_entries(menu).len();
            self.switcher_search.step(step, count);
        } else if !self.step_worktree(step, cx) {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn switcher_enter(&mut self, menu: SwitcherMenu, cx: &mut Context<Self>) {
        if menu == SwitcherMenu::Branch && self.ref_actions_pending() {
            return;
        }
        let entries = self.switcher_entries(menu);
        let Some(entry) = self
            .switcher_search
            .active(entries.len())
            .and_then(|index| entries.into_iter().nth(index))
        else {
            return;
        };
        self.switcher_menu = None;
        self.choose(&entry.pick, cx);
    }

    fn remotes_switcher(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let count = match &self.state {
            RepositoryState::Ready(data) => Some(data.remotes.len()),
            _ => None,
        };
        let label = count.filter(|_| !compact).map(copy::remotes_count_label);
        let panel = self
            .switcher_open(SwitcherMenu::Remotes)
            .then(|| self.switcher_panel(SwitcherMenu::Remotes, cx));
        let id: SharedString = REMOTES_SWITCHER_ID.into();
        self.switcher_trigger(
            (SwitcherMenu::Remotes, count.is_some()),
            Switcher {
                id,
                glyph: Some(IconName::Server),
                label: label.map(SharedString::from),
                tooltip: copy::REMOTES_SWITCHER_TOOLTIP.into(),
                accent: false,
                badge: None,
            },
            panel,
            DropdownAlign::End,
            theme::TOOLBAR_MENU_WIDTH_PX,
            cx,
        )
        .into_any_element()
    }

    fn toolbar_actions(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let toolbar: ToolbarHandler = Self::bind(&entity, Self::toolbar_action);
        let menu: MenuHandler = Self::bind(&entity, Self::menu_action);
        let command: CommandHandler = Self::bind(&entity, Self::command_action);
        let remote = self.remote_handler(cx);
        let remotes = self.remotes_switcher(compact, cx);
        let app: &App = cx;
        repository_toolbar_actions(
            &ToolbarState {
                readiness: ToolbarReadiness {
                    ready: matches!(self.state, RepositoryState::Ready(_)),
                    running: self.commands.running(),
                },
                command_options_ready: self.remote_host.is_some()
                    || self.commands.options().is_some(),
                compact,
                remote_host: self.remote_host.clone(),
                open_menu: self.toolbar_menu,
                command_panel: self.commands.open().and_then(|kind| match &self.state {
                    RepositoryState::Ready(data) => Some(CommandPanelState {
                        kind,
                        draft: self.commands.draft(),
                        repository: data,
                        no_verify: self.commands.push_no_verify(),
                        pull_outcome: self.commands.pull_outcome_for(data.current_branch()),
                    }),
                    _ => None,
                }),
                shortcuts: app.global::<ShortcutRegistry>(),
                focus: &self.toolbar_focus,
                cx: app,
            },
            &ToolbarHandlers { toolbar: &toolbar, command: &command, remote: &remote, menu: &menu },
            remotes,
        )
    }

    fn refresh_working(&mut self, cx: &mut Context<Self>) {
        self.load_undo_steps(cx);
        self.load_working(self.working_target(), cx);
        if let Some(side) = self.working_side
            && !self.coalesced(LoadKind::Diff { review: false })
        {
            self.refresh_working_diff(side, cx);
        }
    }

    fn refresh_working_diff(&mut self, side: WorkingGroup, cx: &mut Context<Self>) {
        if self.diff.reloads_in_place() {
            self.reload_working_diff(side, cx);
        } else {
            self.load_working_diff(side, cx);
        }
    }

    fn reload_working_diff(&mut self, side: WorkingGroup, cx: &mut Context<Self>) {
        let loading = self.scoped_working_diff(side);
        self.refresh_diff(copy::JOB_LOADING_WORKING_DIFF, loading, DiffSlot::History, cx);
    }

    fn refresh_diff(
        &mut self,
        label: &'static str,
        loading: RuntimeFuture<Vec<DiffFile>>,
        slot: DiffSlot,
        cx: &mut Context<Self>,
    ) {
        let generation = self.slot_diff(slot).generation();
        self.spawn_single_flight(
            LoadKind::Diff { review: slot == DiffSlot::Review },
            label,
            loading,
            cx,
            move |view, outcome, cx| {
                let width = flow_width_px(&view.diff_scroll);
                let before = view.slot_diff(slot).row_heights(width);
                match view.slot_diff_mut(slot).refresh(generation, outcome) {
                    DiffEffect::Applied => {
                        if slot == view.shown_slot() {
                            let after = view.slot_diff(slot).row_heights(width);
                            keep_top(&view.diff_scroll, &before, &after);
                        }
                        view.after_diff_applied(slot, cx);
                    }
                    DiffEffect::Failed(detail) => {
                        push_note(&view.messages, copy::DIFF_LOAD_FAILED, Some(detail), cx)
                    }
                    DiffEffect::Stale | DiffEffect::Unchanged | DiffEffect::TooLarge => {}
                }
                cx.notify();
            },
        );
    }

    fn reload_lfs_text(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        let range = self.range_files().zip(self.compare_file);
        let loading = if slot == DiffSlot::Review {
            let Some(record) = self.local_review.record().cloned() else { return };
            self.runtime.local_review_diff(self.path.clone(), record)
        } else if let Some((target, file)) = range.and_then(|(range, at)| range.request(at)) {
            let ignore_whitespace = self.diff.ignore_whitespace();
            self.runtime.file_diff(self.path.clone(), target, file, ignore_whitespace)
        } else if self.comparing() {
            let Some(compare) =
                self.shown_compare.as_ref().and_then(|shown| shown.workdir.as_ref())
            else {
                return;
            };
            self.workdir_compare_diff(compare)
        } else if let Some(preview) = &self.shown_stash {
            self.runtime.working_diff(self.path.clone(), preview.target())
        } else if let Some(side) = self.working_side.filter(|_| self.diff.reloads_in_place()) {
            self.scoped_working_diff(side)
        } else {
            let Some((path, sha)) = self.revision_file() else { return };
            let Some((node, _)) = self.graph.detail(&sha) else { return };
            let target = commit_diff_target(&sha, &node.parents);
            self.scoped_diff(self.path.clone(), target, Some(path))
        };
        self.refresh_diff(copy::JOB_LOADING_DIFF, loading, slot, cx);
    }

    fn fail_mutation(
        &mut self,
        failure: &'static str,
        action: Option<ComposerAction>,
        error: Error,
        cx: &mut Context<Self>,
    ) {
        if action.is_none() {
            self.refresh_working(cx);
        }
        push_failure(&self.messages, failure, &error, cx);
        cx.notify();
    }

    fn hunk_mutation(
        &mut self,
        action: HunkKind,
        file: usize,
        hunk: usize,
        cx: &mut Context<Self>,
    ) {
        match self.diff.hunk_selection(file, hunk) {
            Some(selection) => {
                self.run_mutation(WorkingMutation::for_hunk(action, selection), None, cx)
            }
            None => self.report_hunk_not_actionable(cx),
        }
    }

    fn report_hunk_not_actionable(&self, cx: &mut Context<Self>) {
        push_note(&self.messages, copy::HUNK_NOT_ACTIONABLE, None, cx);
    }

    fn toggle_line(&mut self, anchor: LineAnchor, cx: &mut Context<Self>) {
        self.diff.toggle_line(anchor);
        cx.notify();
    }

    fn line_action(&self, cx: &mut Context<Self>) -> Option<LineAction> {
        self.working_side.filter(|side| side.selects_lines())?;
        Some(Self::bind(&cx.entity(), Self::toggle_line))
    }

    fn request_discard(
        &mut self,
        file: usize,
        hunk: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.diff.discard_target(file, hunk) {
            Some(target) => {
                self.pending_discard = Some(target);
                window.focus(&self.discard_focus, cx);
            }
            None => self.report_hunk_not_actionable(cx),
        }
        cx.notify();
    }

    fn confirm_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.root_focus, cx);
        if let Some(DiscardTarget { selection, .. }) = self.pending_discard.take() {
            self.run_mutation(WorkingMutation::for_hunk(HunkKind::Discard, selection), None, cx);
        }
        cx.notify();
    }

    fn cancel_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_discard = None;
        window.focus(&self.root_focus, cx);
        cx.notify();
    }

    fn discard_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let entity = cx.entity();
        self.pending_discard.as_ref().map(|target| {
            let confirm = entity.clone();
            let cancel = entity;
            let panel = consequence_confirmation(
                DISCARD_CONFIRMATION,
                &target.confirmation(),
                &target.consequence(),
                Box::new(move |_, window, cx| {
                    confirm.update(cx, |view, cx| view.confirm_discard(window, cx))
                }),
                Box::new(move |_, window, cx| {
                    cancel.update(cx, |view, cx| view.cancel_discard(window, cx))
                }),
            );
            guarded_destructive_overlay(panel, &self.discard_focus, cx, |view, window, cx| {
                view.cancel_discard(window, cx)
            })
        })
    }

    fn toggle_amend(&mut self, cx: &mut Context<Self>) {
        let head = self.shown().head_sha().map(str::to_owned);
        self.composer.toggle_amend(head.as_deref());
        self.refresh_amend_notices(cx);
        cx.notify();
    }

    fn retarget_amend(&mut self, cx: &mut Context<Self>) {
        let head = self.shown().head_sha().map(str::to_owned);
        self.composer.retarget_amend(head.as_deref());
        self.refresh_amend_notices(cx);
        cx.notify();
    }

    fn toggle_author(&mut self, cx: &mut Context<Self>) {
        self.composer.toggle_author(self.identity.as_ref());
        if self.composer.author_editing() {
            self.composer_focus = Some(ComposerField::AuthorName);
        }
        cx.notify();
    }

    fn edit_composer(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut ComposerModel)) {
        edit(&mut self.composer);
        cx.notify();
    }

    fn submit_commit(&mut self, cx: &mut Context<Self>) {
        let action = if self.composer.push_after() {
            ComposerAction::CommitAndPush
        } else {
            ComposerAction::Commit
        };
        let now = chrono::Local::now();
        let moment = CommitMoment {
            timestamp: now.timestamp(),
            offset_minutes: now.offset().local_minus_utc() / SECONDS_PER_MINUTE,
        };
        let target = self.working_target();
        let model = match target {
            WorkingTarget::Current => &mut self.working,
            WorkingTarget::Inspected => &mut self.inspected_working,
        };
        match model.submit_commit(&self.composer, self.identity.as_ref(), moment) {
            Ok(plan) => self.spawn_mutation(plan, Some(action), cx),
            Err(refusal) => {
                let line = match refusal {
                    ComposerRefusal::EmptyMessage => copy::COMPOSER_EMPTY_MESSAGE,
                    ComposerRefusal::NothingStaged => copy::COMPOSER_NOTHING_STAGED,
                    ComposerRefusal::IdentityMissing => copy::COMPOSER_IDENTITY_MISSING,
                    ComposerRefusal::AuthorIncomplete => copy::COMPOSER_AUTHOR_INCOMPLETE,
                    ComposerRefusal::AmendHeadUnknown => copy::COMPOSER_AMEND_HEAD_UNKNOWN,
                    ComposerRefusal::AmendHeadChanged => copy::COMPOSER_AMEND_HEAD_CHANGED,
                    ComposerRefusal::Busy => copy::COMPOSER_BUSY,
                };
                push_note(&self.messages, line, None, cx);
            }
        }
        cx.notify();
    }

    pub fn shortcut(&mut self, shortcut: RepositoryShortcut, cx: &mut Context<Self>) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        match shortcut {
            RepositoryShortcut::FocusSearch => self.focus_surface_search(cx),
            RepositoryShortcut::ToggleBlame => self.toggle_blame(cx),
            RepositoryShortcut::Run(kind) => self.command_action(CommandAction::Run(kind), cx),
            RepositoryShortcut::Commit => self.submit_commit(cx),
            RepositoryShortcut::Stage => self.move_selected(WorkingGroup::Unstaged, cx),
            RepositoryShortcut::Unstage => self.move_selected(WorkingGroup::Staged, cx),
            RepositoryShortcut::MoveCommit(direction) => self.move_selected_commit(direction, cx),
            RepositoryShortcut::DiffHunk { forward } => self.step_diff_hunk(forward, cx),
            RepositoryShortcut::PullRequestMerge(kind) => {
                if self.subview == RepositorySubview::PullRequests {
                    self.pull_request_bar_action(kind.bar_action(), cx)
                }
            }
        }
    }

    fn step_diff_hunk(&mut self, forward: bool, cx: &mut Context<Self>) {
        step_hunk(self.shown_diff(), &self.diff_scroll, forward);
        cx.notify();
    }

    pub fn open_surface(&mut self, surface: RepositorySurface, cx: &mut Context<Self>) {
        if !matches!(self.state, RepositoryState::Ready(_)) {
            return;
        }
        match surface {
            RepositorySurface::PullRequests => {
                self.show_subview(RepositorySubview::PullRequests, cx)
            }
            RepositorySurface::Issues => self.show_subview(RepositorySubview::Issues, cx),
            RepositorySurface::Stack => self.show_subview(RepositorySubview::Stacks, cx),
            RepositorySurface::HistoryPurge => self.purge_action(PurgeAction::Open, cx),
            RepositorySurface::BranchReview => {
                self.open_branch_review(cx);
                cx.notify();
            }
            RepositorySurface::Releases => {
                if self.close_panels(cx) {
                    self.release.open();
                }
                cx.notify();
            }
            RepositorySurface::Settings => self.settings_action(
                RepositorySettingsAction::Select(RepositorySettingsTab::General),
                cx,
            ),
            RepositorySurface::Stashes => {
                self.management_action(ManagementAction::Open(ManagementTab::Stashes), cx)
            }
            RepositorySurface::Worktrees => {
                self.management_action(ManagementAction::Open(ManagementTab::Worktrees), cx)
            }
            RepositorySurface::Discards => self.open_discards_modal(cx),
        }
    }

    fn repository_data(&self) -> Option<&RepositoryData> {
        match &self.state {
            RepositoryState::Ready(data) => Some(data),
            _ => None,
        }
    }

    pub fn branch_color(path: &str, branch: &str, cx: &App) -> usize {
        let repository = cx
            .try_global::<OpenRepositories>()
            .and_then(|open| open.0.get(Path::new(path)))
            .and_then(|view| view.upgrade());
        let trunk = repository
            .as_ref()
            .and_then(|view| view.read(cx).repository_data())
            .and_then(|data| data.trunk());
        theme::branch_color_index(branch, trunk)
    }

    pub fn palette_refs(&self) -> Vec<RefRowView> {
        let RepositoryState::Ready(data) = &self.state else {
            return Vec::new();
        };
        sidebar_sections(data, "")
            .into_iter()
            .filter(|section| {
                matches!(
                    section.kind,
                    RefSectionKind::Branches | RefSectionKind::Remotes | RefSectionKind::Tags
                )
            })
            .flat_map(|section| section.groups)
            .flat_map(|group| group.rows)
            .collect()
    }

    fn move_selected(&mut self, from: WorkingGroup, cx: &mut Context<Self>) {
        if let Some(plan) = self.shown_mut().move_selected(from) {
            self.run_mutation(plan, None, cx);
        }
    }

    fn revision_target(&self) -> Option<DiffTarget> {
        let sha = self.graph_selected.as_ref().filter(|_| self.shown_stash.is_none())?;
        let (node, _) = self.graph.detail(sha)?;
        Some(commit_diff_target(sha, &node.parents))
    }

    fn revert_hunk(&mut self, file: usize, hunk: usize, cx: &mut Context<Self>) {
        let operation = self
            .revision_target()
            .and_then(|target| self.diff.revert_operation(&target, file, hunk));
        match operation {
            Some(operation) => self.run_mutation(WorkingMutation::revert_hunk(operation), None, cx),
            None => self.report_hunk_not_actionable(cx),
        }
    }

    fn revert_action(&self, cx: &mut Context<Self>) -> Option<HunkAction> {
        let entity = cx.entity();
        (!self.comparing() && self.revision_target().is_some())
            .then(|| revert_hunk_action(entity, Self::revert_hunk))
    }

    fn hunk_action(&self, cx: &mut Context<Self>) -> Option<HunkAction> {
        let Some(side) = self.working_side else {
            return self.revert_action(cx);
        };
        let entity = cx.entity();
        Some(Rc::new(move |file: usize, hunk: usize, chosen: usize| {
            let primary_entity = entity.clone();
            let discard_entity = entity.clone();
            match side {
                WorkingGroup::Conflicted => None,
                WorkingGroup::Staged => Some(
                    hunk_actions(
                        hunk_unstage_id(file, hunk),
                        if chosen > 0 { copy::ACTION_UNSTAGE_LINES } else { copy::HUNK_UNSTAGE },
                        move |_, _, cx| {
                            primary_entity.update(cx, |view, cx| {
                                view.hunk_mutation(HunkKind::Unstage, file, hunk, cx)
                            })
                        },
                        None,
                    )
                    .into_any_element(),
                ),
                WorkingGroup::Unstaged | WorkingGroup::Untracked => {
                    let on_discard: ClickHandler = Box::new(move |_, window, cx| {
                        discard_entity
                            .update(cx, |view, cx| view.request_discard(file, hunk, window, cx))
                    });
                    Some(
                        hunk_actions(
                            hunk_stage_id(file, hunk),
                            if chosen > 0 { copy::ACTION_STAGE_LINES } else { copy::HUNK_STAGE },
                            move |_, _, cx| {
                                primary_entity.update(cx, |view, cx| {
                                    view.hunk_mutation(HunkKind::Stage, file, hunk, cx)
                                })
                            },
                            Some((
                                hunk_discard_id(file, hunk).into(),
                                if chosen > 0 {
                                    copy::ACTION_DISCARD_LINES
                                } else {
                                    copy::HUNK_DISCARD
                                },
                                on_discard,
                            )),
                        )
                        .into_any_element(),
                    )
                }
            }
        }))
    }

    fn composer_field(&self, field: ComposerField, cx: &mut Context<Self>) -> TextInput {
        let (id, text, placeholder, lines, multiline) = match field {
            ComposerField::Summary => (
                COMPOSER_SUMMARY_ID,
                self.composer.summary(),
                copy::COMPOSER_SUMMARY_PLACEHOLDER,
                theme::COMPOSER_SUMMARY_MIN_HEIGHT_PX,
                false,
            ),
            ComposerField::Description => (
                COMPOSER_DESCRIPTION_ID,
                self.composer.description(),
                copy::COMPOSER_DESCRIPTION_PLACEHOLDER,
                theme::COMPOSER_DESCRIPTION_MIN_HEIGHT_PX,
                true,
            ),
            ComposerField::AuthorName => (
                COMPOSER_AUTHOR_NAME_ID,
                self.composer.author_name(),
                copy::COMPOSER_AUTHOR_NAME_PLACEHOLDER,
                theme::COMPOSER_SUMMARY_MIN_HEIGHT_PX,
                false,
            ),
            ComposerField::AuthorEmail => (
                COMPOSER_AUTHOR_EMAIL_ID,
                self.composer.author_email(),
                copy::COMPOSER_AUTHOR_EMAIL_PLACEHOLDER,
                theme::COMPOSER_SUMMARY_MIN_HEIGHT_PX,
                false,
            ),
        };
        let entity = cx.entity();
        let on_focus: ActionHandler<ComposerField> = {
            let entity = entity.clone();
            Rc::new(move |field, cx: &mut App| {
                entity.update(cx, |this, cx| {
                    this.composer.focus(field);
                    cx.notify();
                })
            })
        };
        let input = text_input(id, text, placeholder, move |text, _, cx| {
            entity.update(cx, |this, cx| {
                this.composer.focus(field);
                this.composer.set_active_text(text);
                if field == ComposerField::Summary {
                    this.load_commit_prefix(cx);
                }
                cx.notify();
            })
        })
        .multiline_when(multiline, lines)
        .focus_now(self.composer_focus == Some(field))
        .on_focus_action(&on_focus, field)
        .tab_navigates()
        .selector(id);
        match field {
            ComposerField::Summary => input.embedded(),
            _ => input,
        }
    }

    fn status_column(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let on_select: WorkingRowAction = Self::bind(&entity, Self::select_working);
        let on_toggle: WorkingRowAction = Self::bind(&entity, Self::toggle_working);
        let on_row_context: WorkingRowContext = {
            let entity = entity.clone();
            Rc::new(move |index: usize, position: Point<Pixels>, cx: &mut App| {
                entity.update(cx, |view, cx| view.open_working_menu(index, position, cx));
            })
        };
        let on_collapse: WorkingGroupAction = {
            let entity = entity.clone();
            Rc::new(move |group: WorkingGroup, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.shown_mut().toggle_group(group);
                    cx.notify();
                });
            })
        };
        let on_hover: WorkingRowHover = {
            let entity = entity.clone();
            Rc::new(move |index: usize, entered: bool, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    if view.shown_mut().set_hover(index, entered) {
                        view.history_scopes.working.update(cx, |_, working| working.notify());
                    }
                });
            })
        };
        let on_bulk: WorkingGroupAction = Self::bind(&entity, Self::bulk_working);
        let filter_count = SharedString::from(copy::filter_count(
            self.shown().matched_count(),
            self.shown().tracked_count(),
        ));
        let filter = self
            .search_field_with(WORKING_FILTER_ID, |state| counted_input_field(state, filter_count))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_ESCAPE {
                    if !this.shown().filter().is_empty() {
                        this.shown_mut().set_filter(String::new());
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
            }));
        let open_discards = {
            let entity = entity.clone();
            icon_button(
                WORKING_DISCARDS_OPEN_ID,
                IconName::ArchiveRestore,
                copy::DISCARDS_OPEN,
                IconButtonKind::Compact,
                press(move |_, _, cx| {
                    entity
                        .update(cx, |view, cx| view.open_surface(RepositorySurface::Discards, cx));
                }),
            )
        };
        let filter =
            layout::inline(px(theme::SPACE_8_PX)).child(filter.flex_1()).child(open_discards);
        let tree = working_tree(
            &WorkingTree {
                model: self.shown(),
                ownership: self.inspected.is_none().then_some(&self.ownership),
                scrolls: &self.working_scrolls,
                title: self.working_title(),
                path: self.working_path_line(),
            },
            filter,
            &WorkingActions {
                select: on_select,
                toggle: on_toggle,
                collapse: on_collapse,
                context: on_row_context,
                hover: on_hover,
                bulk: on_bulk,
            },
        );
        let summary = self.composer_field(ComposerField::Summary, cx);
        let description = self.composer_field(ComposerField::Description, cx);
        let author = AuthorFields {
            name: self.composer_field(ComposerField::AuthorName, cx),
            email: self.composer_field(ComposerField::AuthorEmail, cx),
        };
        let identity = self.identity.as_ref().map(|identity| {
            SharedString::from(copy::identity_line(&identity.name, &identity.email))
        });
        let options = entity.clone();
        let push_after = entity.clone();
        let skip_hooks = entity.clone();
        let toggle_author = entity.clone();
        let amend = entity.clone();
        let retarget = entity.clone();
        let suggest = entity.clone();
        let commit = entity;
        let composer_available = !matches!(self.shown().status(), WorkingStatus::Unavailable(_));
        let head = self.shown().head_sha();
        let staged = self.shown().staged_count();
        let committing = self.shown().committing();
        let refusal = self.composer.checked(staged, self.identity.as_ref(), head).err();
        let commit_blocked = self.shown().mutating() || refusal.is_some();
        let remote_warning = self
            .noticed
            .remote_rewrite
            .as_ref()
            .and_then(|read| crate::model::ConsequenceView::of(read).lines.into_iter().next());
        let docked = commit_composer(
            summary,
            description,
            author,
            &CommitComposer {
                options_open: self.composer.options_open(),
                push_after: self.composer.push_after(),
                skip_hooks: self.composer.skip_hooks(),
                remaining: self.composer.summary_remaining(),
                amend: self.composer.amend(),
                remote_warning,
                amend_state: self.composer.amend_state(head),
                staged,
                committing,
                commit_blocked,
                identity_missing: matches!(refusal, Some(ComposerRefusal::IdentityMissing)),
                amend_available: head.is_some(),
                author_editing: self.composer.author_editing(),
                identity,
                suggestion: self
                    .commit_prefix
                    .as_deref()
                    .filter(|prefix| !self.composer.commit_summary().starts_with(prefix))
                    .map(|prefix| SharedString::from(copy::composer_suggestion_line(prefix))),
            },
            ComposerHandlers {
                on_options: Box::new(move |_, _, cx| {
                    options.update(cx, |view, cx| {
                        view.edit_composer(cx, ComposerModel::toggle_options)
                    })
                }),
                on_push_after: Box::new(move |_, _, cx| {
                    push_after.update(cx, |view, cx| {
                        view.edit_composer(cx, ComposerModel::toggle_push_after)
                    })
                }),
                on_skip_hooks: Box::new(move |_, _, cx| {
                    skip_hooks.update(cx, |view, cx| {
                        view.edit_composer(cx, ComposerModel::toggle_skip_hooks)
                    })
                }),
                on_author: Box::new(move |_, _, cx| {
                    toggle_author.update(cx, |view, cx| view.toggle_author(cx))
                }),
                on_amend: Box::new(move |_, _, cx| {
                    amend.update(cx, |view, cx| view.toggle_amend(cx))
                }),
                on_retarget: Box::new(move |_, _, cx| {
                    retarget.update(cx, |view, cx| view.retarget_amend(cx))
                }),
                on_suggestion: Box::new(move |_, _, cx| {
                    suggest.update(cx, |view, cx| view.apply_suggestion(cx))
                }),
                on_commit: Box::new(move |_, _, cx| {
                    commit.update(cx, |view, cx| view.submit_commit(cx))
                }),
            },
        );
        div()
            .debug_selector(|| WORKING_PANEL_SELECTOR.to_owned())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(tree)
            .children(composer_available.then_some(docked))
    }

    fn centre_bar(&self, find_panel: Div, cx: &mut Context<Self>) -> Div {
        let compare_form = menu_row(
            HISTORY_COMPARE_FORM_MENU_ID,
            copy::COMPARE_FORM_ACTION,
            false,
            press(cx.listener(|this, _: &ClickEvent, _, cx| this.open_compare_form(cx))),
        );
        let browse =
            self.graph_selected.as_ref().filter(|_| self.shown_stash.is_none()).map(|_| {
                menu_row(
                    REVISION_BROWSER_MENU_ID,
                    copy::REVISION_BROWSER_ACTION,
                    false,
                    press(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.open_revision_browser(cx)),
                    ),
                )
            });
        let purge = menu_row(
            HISTORY_PURGE_MENU_ID,
            copy::HISTORY_PURGE_TITLE,
            false,
            press(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.history_menu_open = false;
                this.open_history_purge(None, cx);
                cx.notify();
            })),
        );
        let panel = self
            .history_menu_open
            .then(|| v_flex().child(compare_form).children(browse).child(purge).into_any_element());
        let menu = dropdown_host(
            HISTORY_ACTIONS_ID,
            icon_button(
                HISTORY_ACTIONS_ID,
                IconName::Ellipsis,
                copy::HISTORY_ACTIONS,
                IconButtonKind::Toggle { pressed: self.history_menu_open },
                press(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_history_menu(cx))),
            ),
            panel,
            theme::HISTORY_MENU_WIDTH_PX,
            DropdownAlign::End,
            cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_history_menu(cx)),
        );
        let compare = self.compare_order().map(|_| {
            secondary_button(
                HISTORY_COMPARE_ID,
                copy::COMPARE_ACTION,
                cx.listener(|this, _: &ClickEvent, _, cx| this.compare_selected(cx)),
            )
            .into_any_element()
        });
        let actions = [menu.into_any_element()].into_iter().chain(compare).collect();
        centre_bar(vec![find_panel.flex_1().min_w_0().into_any_element()], actions)
    }

    fn set_layout(&mut self, layout: DiffLayout, cx: &mut Context<Self>) {
        self.shown_diff_mut().set_layout(layout);
        cx.notify();
    }

    fn split_handle(
        &self,
        id: &'static str,
        side: SplitSide,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let active = self.drag.is_some_and(|drag| drag.side() == side);
        split_pane_handle(
            id,
            active,
            side.axis(),
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.begin_drag(side, event, window, cx)
            }),
            cx.listener(move |this, _: &ClickEvent, _, cx| this.reset_split(side, cx)),
        )
    }

    fn reset_split(&mut self, side: SplitSide, cx: &mut Context<Self>) {
        let default = SplitLayout::new(side);
        match side {
            SplitSide::Sidebar => self.sidebar = default,
            SplitSide::Inspector => self.inspector = default,
            SplitSide::PullRequest => self.pull_request_detail = default,
            SplitSide::Diff => self.diff_height = side.default_size(),
            SplitSide::ReviewTree | SplitSide::ReviewSide | SplitSide::ReviewPreview => {
                self.review_panes.reset(side)
            }
        }
        cx.notify();
    }

    fn begin_drag(
        &mut self,
        side: SplitSide,
        event: &MouseDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let size = match side {
            SplitSide::Sidebar => self.sidebar.width(),
            SplitSide::Inspector => self.inspector.width(),
            SplitSide::PullRequest => self.pull_request_detail.width(),
            SplitSide::Diff => self.diff_height,
            SplitSide::ReviewSide => {
                self.review_panes.side_width(crate::views::stage_width(window))
            }
            SplitSide::ReviewTree | SplitSide::ReviewPreview => {
                self.review_panes.layout(side).width()
            }
        };
        self.drag = Some(SplitDrag::begin(side, side.pointer(event.position), size));
        cx.notify();
    }

    pub(super) fn run_branch_contains(&mut self, cx: &mut Context<Self>) {
        let begun = self.branch_contains.begin(&self.filter);
        if begun.is_some() || contains_revision(&self.filter).is_none() {
            self.cancel_flight(LoadKind::BranchContains, cx);
            self.branch_contains_debounce = None;
        }
        let Some((generation, revision)) = begun else {
            return;
        };
        self.branch_contains_debounce =
            Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(BRANCH_CONTAINS_DEBOUNCE).await;
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| view.scan_branch_contains(generation, revision, cx));
                }
            }));
    }

    fn scan_branch_contains(&mut self, generation: u64, revision: String, cx: &mut Context<Self>) {
        if !self.branch_contains.admits(generation) {
            return;
        }
        let loading = self.runtime.branches_containing(self.path.clone(), revision);
        self.spawn_single_flight(
            LoadKind::BranchContains,
            copy::JOB_BRANCH_CONTAINS,
            loading,
            cx,
            move |view, outcome, cx| {
                if let Some(error) = view.branch_contains.apply(generation, outcome) {
                    push_failure(&view.messages, copy::BRANCH_CONTAINS_FAILED, &error, cx);
                }
            },
        );
    }

    fn run_code_search(&mut self, cx: &mut Context<Self>) {
        let pattern = self.find.query().to_owned();
        if pattern.len() > theme::CODE_SEARCH_MAX_PATTERN_BYTES {
            push_note(&self.messages, copy::CODE_SEARCH_TOO_LONG, None, cx);
            return;
        }
        let ready = matches!(self.state, RepositoryState::Ready(_))
            && self.graph.status() != GraphStatus::Failed;
        let Some((generation, request)) = self.code_search.begin(ready, &pattern) else {
            return;
        };
        let loading = self.runtime.history_search(self.path.clone(), request);
        self.spawn_tracked(copy::JOB_CODE_SEARCH, loading, cx, move |view, outcome, cx| match view
            .code_search
            .apply(generation, outcome)
        {
            CodeSearchEffect::Failed(detail) => {
                push_note(&view.messages, copy::CODE_SEARCH_FAILED, Some(detail), cx);
            }
            CodeSearchEffect::Applied => {
                if let Some(sha) = view.code_search.oid_hit(&pattern).map(str::to_owned) {
                    view.reveal_commit(&sha, cx);
                }
            }
            CodeSearchEffect::Stale => {}
        });
        cx.notify();
    }

    fn reveal_commit(&mut self, revision: &str, cx: &mut Context<Self>) {
        self.open_diff(cx);
        self.select_revealed(revision, cx);
    }

    fn select_revealed(&mut self, revision: &str, cx: &mut Context<Self>) {
        self.restart_reveal();
        if self.show_revealed(revision, cx) {
            return;
        }
        let known_snapshot = self.graph.snapshot().map(str::to_owned);
        self.reveal_window(revision, known_snapshot, cx);
    }

    fn begin_reveal(&mut self, cx: &mut Context<Self>) {
        self.restart_reveal();
        self.open_diff(cx);
    }

    fn restart_reveal(&mut self) {
        self.supersede_reveal();
        self.reveal_retries = 0;
    }

    fn supersede_reveal(&mut self) {
        self.reveal_generation += 1;
        self.revealing = None;
    }

    fn reveal_window(
        &mut self,
        revision: &str,
        known_snapshot: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.supersede_reveal();
        self.history_job_id(cx);
        let generation = self.reveal_generation;
        self.revealing = Some(revision.to_owned());
        let revealing = self.runtime.reveal_commit(
            self.path.clone(),
            revision.to_owned(),
            known_snapshot,
            self.graph.pinned_sha().map(str::to_owned),
            self.graph.seed_filter(),
        );
        let job = Rc::clone(&self.history_job);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let revision = revision.to_owned();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_REVEALING_COMMIT, revealing, cx).await;
            match this.upgrade() {
                Some(view) => {
                    view.update(cx, |view, cx| {
                        view.apply_reveal(generation, &revision, outcome, cx)
                    });
                }
                None => finish_orphaned_history_job(&job, &jobs, &messages, cx),
            }
        })
        .detach();
    }

    fn apply_reveal(
        &mut self,
        generation: u64,
        revision: &str,
        outcome: Result<(String, RevealOutcome)>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.reveal_generation {
            if self.revealing.is_none() {
                if self.graph.staging() {
                    self.load_page(cx);
                }
                self.sync_history_job(cx);
            }
            return;
        }
        self.revealing = None;
        match outcome {
            Ok((sha, RevealOutcome::Window(range))) if self.release_source(cx) => {
                let effect = self.graph.show_window(range);
                self.drop_retired_rows(cx);
                self.refresh_graph_hover();
                match effect {
                    PageEffect::Failed(detail) | PageEffect::Unavailable(detail) => {
                        self.report_history_failure(detail, cx)
                    }
                    PageEffect::Restart => {
                        self.revealing = Some(revision.to_owned());
                        self.restart_history(cx)
                    }
                    PageEffect::Applied
                    | PageEffect::Stale
                    | PageEffect::Prepended
                    | PageEffect::Retry { .. }
                    | PageEffect::Abandoned
                    | PageEffect::Stopped => {
                        self.show_revealed(&sha, cx);
                    }
                }
            }
            Ok((_, RevealOutcome::Window(_))) => self.load_page(cx),
            Ok((_, RevealOutcome::Unreachable)) => {
                push_note(&self.messages, copy::COMMIT_UNREACHABLE, Some(revision.to_owned()), cx);
                self.load_page(cx);
            }
            Err(error) if is_live_duplicate(&error) && !is_scheduler_shutdown(&error) => {
                self.reveal_window(revision, None, cx);
            }
            Err(error) if is_superseded(&error) && self.reveal_retries < REVEAL_RETRY_LIMIT => {
                self.reveal_retries += 1;
                self.reveal_window(revision, None, cx);
            }
            Err(error) => {
                self.report_history_failure(error.to_string(), cx);
                self.load_page(cx);
                self.verify_selection(cx);
            }
        }
        self.sync_history_job(cx);
        cx.notify();
    }

    fn show_revealed(&mut self, sha: &str, cx: &mut Context<Self>) -> bool {
        let Some((_, parents)) = self.graph.locate(sha) else {
            return false;
        };
        self.scroll_anchor = None;
        if self.select_commit(sha, parents, SelectionGesture::Replace, cx) {
            self.scroll_graph_to_sha(sha);
        }
        true
    }

    pub fn selected_commit(&self) -> Option<&str> {
        self.graph_selected.as_deref()
    }

    fn column_gesture(
        &mut self,
        column: GraphColumn,
        gesture: ColumnGesture,
        cx: &mut Context<Self>,
    ) {
        match gesture {
            ColumnGesture::Begin(pointer_x) => self.graph_columns.begin(column, pointer_x),
            ColumnGesture::Reset => self.graph_columns.reset(column),
        }
        cx.notify();
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.graph_columns.dragging().is_some() {
            if event.pressed_button == Some(MouseButton::Left) {
                self.graph_columns.drag_to(f32::from(event.position.x));
            } else {
                self.graph_columns.end();
            }
            cx.notify();
            return;
        }
        let Some(drag) = self.drag else {
            return;
        };
        if event.pressed_button == Some(MouseButton::Left) {
            let size = drag.size_at(drag.side().pointer(event.position));
            match drag.side() {
                SplitSide::Sidebar => self.sidebar.set_width(size),
                SplitSide::Inspector => self.inspector.set_width(size),
                SplitSide::PullRequest => self.pull_request_detail.set_width(size),
                SplitSide::Diff => self.diff_height = size,
                side @ (SplitSide::ReviewTree
                | SplitSide::ReviewSide
                | SplitSide::ReviewPreview) => self.review_panes.layout_mut(side).set_width(size),
            }
            self.diff_pane_touched = true;
        } else {
            self.drag = None;
        }
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        self.graph_columns.end();
        if self.drag.take().is_some() {
            if self.pane_layout_changed() {
                self.persist_pane_layout(cx);
            }
            cx.notify();
        }
    }

    fn source_file(&self) -> Option<String> {
        match self.revision_file() {
            Some((path, _)) => Some(path),
            None => self.pending_file.as_ref().map(ToString::to_string),
        }
    }

    fn open_source(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.source_file() else {
            return;
        };
        self.source_editor = None;
        let generation = self.source.begin_open(&file);
        let loading = self.runtime.working_file(self.shown_path(), file);
        self.spawn_tracked(copy::JOB_OPENING_FILE, loading, cx, move |view, outcome, cx| {
            view.apply_source_read(generation, outcome, cx)
        });
        cx.notify();
    }

    fn apply_source_read(
        &mut self,
        generation: u64,
        outcome: Result<WorkingFileRead>,
        cx: &mut Context<Self>,
    ) {
        match self.source.apply_read(generation, outcome) {
            SourceEffect::Refused(reason) => {
                push_note(&self.messages, copy::SOURCE_UNAVAILABLE, Some(reason), cx)
            }
            SourceEffect::Failed(detail) => {
                push_note(&self.messages, copy::SOURCE_OPEN_FAILED, Some(detail), cx)
            }
            SourceEffect::Opened | SourceEffect::Saved | SourceEffect::Stale => {}
        }
        cx.notify();
    }

    fn save_source(&mut self, cx: &mut Context<Self>) {
        let Some((generation, request)) = self.source.begin_save() else {
            return;
        };
        if let Some(editor) = &self.source_editor {
            editor.lock(cx);
        }
        let saving = self.runtime.save_working_file(self.shown_path(), request);
        self.spawn_tracked(copy::JOB_SAVING_FILE, saving, cx, move |view, outcome, cx| {
            view.apply_source_save(generation, outcome, cx)
        });
        cx.notify();
    }

    fn apply_source_save(
        &mut self,
        generation: u64,
        outcome: Result<WorkingFileSave>,
        cx: &mut Context<Self>,
    ) {
        match self.source.apply_save(generation, outcome) {
            SourceEffect::Failed(detail) => {
                push_note(&self.messages, copy::SOURCE_SAVE_FAILED, Some(detail), cx)
            }
            SourceEffect::Saved => {
                self.source.close_unless_dirty();
                if let Some(side) = self.working_side {
                    self.refresh_working_diff(side, cx);
                }
            }
            SourceEffect::Opened | SourceEffect::Refused(_) | SourceEffect::Stale => {}
        }
        cx.notify();
    }

    fn cancel_source(&mut self, cx: &mut Context<Self>) {
        self.source.close();
        cx.notify();
    }

    fn sync_source_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.source.phase(), SourcePhase::Editing | SourcePhase::Saving) {
            self.source_editor = None;
            return;
        }
        if self.source_editor.is_some() {
            return;
        }
        let Some(path) = self.source.path().map(str::to_owned) else {
            return;
        };
        self.source_editor =
            Some(CodeEditor::new(&path, self.source.content(), window, cx, |view, text, _, cx| {
                view.source.edit(text);
                cx.notify();
            }));
    }

    fn source_input(&self) -> AnyElement {
        match &self.source_editor {
            Some(editor) => {
                editor.element(self.source.phase() == SourcePhase::Saving).into_any_element()
            }
            None => div().into_any_element(),
        }
    }

    fn edit_action(&self, in_revision: bool, cx: &mut Context<Self>) -> Option<FocusAction> {
        let working_source = self.working_side.is_some_and(WorkingGroup::edits_source)
            && self.pending_file.is_some();
        let editable = (in_revision || working_source) && self.diff.status() == DiffStatus::Ready;
        editable.then(|| Self::view_action(&cx.entity(), Self::open_source))
    }

    fn bind<A: 'static>(
        entity: &Entity<Self>,
        run: fn(&mut Self, A, &mut Context<Self>),
    ) -> ActionHandler<A> {
        let entity = entity.clone();
        Rc::new(move |action, cx: &mut App| entity.update(cx, |view, cx| run(view, action, cx)))
    }

    fn view_action(entity: &Entity<Self>, run: fn(&mut Self, &mut Context<Self>)) -> FocusAction {
        let entity = entity.clone();
        Rc::new(move |cx: &mut App| entity.update(cx, run))
    }

    fn slot_diff(&self, slot: DiffSlot) -> &DiffModel {
        match slot {
            DiffSlot::History => &self.diff,
            DiffSlot::Review => &self.review_diff,
        }
    }

    fn slot_diff_mut(&mut self, slot: DiffSlot) -> &mut DiffModel {
        match slot {
            DiffSlot::History => &mut self.diff,
            DiffSlot::Review => &mut self.review_diff,
        }
    }

    fn shown_slot(&self) -> DiffSlot {
        if self.local_review.is_open() { DiffSlot::Review } else { DiffSlot::History }
    }

    fn shown_diff(&self) -> &DiffModel {
        self.slot_diff(self.shown_slot())
    }

    fn shown_diff_mut(&mut self) -> &mut DiffModel {
        self.slot_diff_mut(self.shown_slot())
    }

    fn diff_surface(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let on_layout: LayoutAction = Self::bind(&entity, Self::set_layout);
        let on_focus = Self::view_action(&entity, Self::toggle_focus);
        let on_close: CloseAction = {
            let entity = entity.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                entity.update(cx, |view, cx| view.close_diff(window, cx))
            })
        };
        let history = self.shown_slot() == DiffSlot::History;
        let hunk_action = history.then(|| self.hunk_action(cx)).flatten();
        let line_action = history.then(|| self.line_action(cx)).flatten();
        let revision_file = self.revision_file();
        let on_edit = history.then(|| self.edit_action(revision_file.is_some(), cx)).flatten();
        let on_context: GapAction = {
            let entity = entity.clone();
            Rc::new(move |file: usize, gap: usize, intent: ContextIntent, cx: &mut App| {
                entity.update(cx, |view, cx| view.context_intent(file, gap, intent, cx));
            })
        };
        let on_lfs_download: LfsDownloadAction = {
            let entity = entity.clone();
            let slot = self.shown_slot();
            Rc::new(move |target: LfsDownloadTarget, cx: &mut App| {
                entity.update(cx, |view, cx| view.start_lfs_download(slot, target, cx));
            })
        };
        let lfs_remote = !self.shows_path();
        let revision_tools = history && !self.comparing() && revision_file.is_some();
        let (file_path, revision) = revision_file.unzip();
        let on_mode: ModeAction = Self::bind(&entity, Self::set_diff_mode);
        let on_history = Self::view_action(&entity, Self::toggle_history);
        let on_blame = Self::view_action(&entity, Self::toggle_blame);
        let on_blame_hover = Self::blame_hover_action(&entity);
        let picture_of = |email: &str| self.graph.picture_of(email);
        let blame_card = self.blame_card_host(cx);
        let on_navigate = Self::bind(&entity, Self::detail_intent);
        let on_whitespace = Self::view_action(&entity, Self::toggle_whitespace);
        let on_wrap = Self::view_action(&entity, Self::toggle_wrap);
        let on_less_all = Self::view_action(&entity, Self::less_all_context);
        let on_token = self.dependency_token_hover(cx);
        let on_open_agent_tab = Self::view_action(&entity, |view, cx| {
            view.local_review_action(LocalReviewAction::SelectTab(LocalReviewTab::Agent), cx)
        });
        let dependency_card = self.dependency_card_host(cx);
        let (_, on_issue, _) = self.card_actions(&entity);
        let on_ticket = Self::ticket_hover(&entity);
        let on_hunk_step: HunkStepAction = Self::bind(&entity, Self::step_diff_hunk);
        let viewer = DiffViewer {
            model: self.shown_diff(),
            scroll: &self.diff_scroll,
            hunk_action: hunk_action.as_ref(),
            line_action: line_action.as_ref(),
            range_action: None,
            composer: None,
            focused: self.diff_pane.is_expanded(),
            on_focus: &on_focus,
            on_close: &on_close,
            close_focus: &self.diff_close_focus,
            on_edit: on_edit.as_ref(),
            tools: file_path.as_deref().zip(revision.as_deref()).filter(|_| revision_tools).map(
                |(path, _)| DiffTools {
                    file: FileText { path, content: &self.file_content },
                    on_mode: &on_mode,
                    on_history: &on_history,
                    inspection: self.detail.inspection(),
                    inspection_scroll: &self.inspection_scroll,
                    on_navigate: &on_navigate,
                    on_whitespace: &on_whitespace,
                },
            ),
            blame: revision.as_deref().filter(|_| revision_tools).map(|revision| BlameTools {
                revision,
                on_blame: Some(&on_blame),
                on_blame_hover: &on_blame_hover,
                blame_highlight: self.blame_card.hovered(),
                blame: self.detail.blame(),
                picture_of: &picture_of,
            }),
            on_context: &on_context,
            on_less_all: &on_less_all,
            on_hunk_step: &on_hunk_step,
            on_wrap: &on_wrap,
            dependencies: Some(DependencyLens {
                model: self.dependencies_in(self.shown_slot()),
                on_token: &on_token,
            }),
            agent_markers: (self.shown_slot() == DiffSlot::Review).then_some(AgentMarkers {
                suggestions: self.local_review.pending_suggestions(),
                on_open: &on_open_agent_tab,
            }),
            on_thread: None,
            tickets: Some(TicketLinks {
                binding: self.settings.issue_binding(),
                on_open: &on_issue,
                on_hover: &on_ticket,
            }),
            review_mark: None,
            relation: self
                .range_files()
                .filter(|_| self.shown_slot() == DiffSlot::History)
                .and_then(CompareFiles::old_is_ancestor)
                .map(|ancestor| match ancestor {
                    true => copy::COMPARE_OLD_IS_ANCESTOR,
                    false => copy::COMPARE_OLD_NOT_ANCESTOR,
                }),
            on_lfs_download: &on_lfs_download,
            lfs_remote,
        };
        let diff = diff_viewer(&viewer, &on_layout)
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                if this.dependency_card.open().is_some() {
                    this.dismiss_dependency_card();
                    cx.notify();
                }
            }))
            .children(dependency_card)
            .children(blame_card);
        let surface = match self.source.path() {
            Some(path) if history && self.source.phase() != SourcePhase::Closed => {
                let on_save = Self::view_action(&entity, Self::save_source);
                let on_cancel = Self::view_action(&entity, Self::cancel_source);
                let on_reload = Self::view_action(&entity, Self::open_source);
                source_editor(SourceEditor {
                    path,
                    input: self.source_input(),
                    dirty: self.source.dirty(),
                    saving: self.source.phase() == SourcePhase::Saving,
                    stale: self.source.stale(),
                    actions: Some(SourceActions {
                        on_save: &on_save,
                        on_cancel: &on_cancel,
                        on_reload: &on_reload,
                    }),
                })
            }
            _ => {
                let listed =
                    self.range_files().is_some() || self.diff.status() == DiffStatus::Ready;
                let files = (history && self.comparing() && listed).then(|| {
                    self.diff_file_list(cx)
                        .flex_none()
                        .h_auto()
                        .max_h(px(theme::SOURCE_LIST_MAX_HEIGHT_PX))
                });
                let detail_pane = self.dependency_detail_pane(cx);
                if files.is_none() && detail_pane.is_none() {
                    diff
                } else {
                    v_flex().flex_1().min_h_0().children(files).child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .child(diff.flex_1().min_w_0())
                            .children(detail_pane),
                    )
                }
            }
        };
        surface.track_focus(&self.diff_focus)
    }

    fn shows_working_column(&self) -> bool {
        self.graph_selected.is_none() && self.shown_stash.is_none()
    }

    pub fn right_controls_width_px(&self) -> f32 {
        if self.management.tab().is_some() {
            theme::MANAGEMENT_OVERLAY_WIDTH_PX
        } else if self.subview == RepositorySubview::History && self.shows_working_column() {
            self.inspector.rendered_width()
        } else {
            0.0
        }
    }

    fn toggle_focus(&mut self, cx: &mut Context<Self>) {
        self.diff_pane.toggle_expanded();
        self.drag = None;
        cx.notify();
    }

    pub fn subview(&self) -> RepositorySubview {
        self.subview
    }

    pub fn diff_paths(&self) -> Vec<String> {
        self.diff.new_paths()
    }

    pub fn show_subview(&mut self, subview: RepositorySubview, cx: &mut Context<Self>) {
        self.views_menu_open = false;
        if subview == RepositorySubview::History && self.shown_stash.is_some() {
            self.leave_stash();
            cx.notify();
        }
        if subview == self.subview {
            if self.overlay_open() || self.management.branch_form_open() {
                self.close_panels(cx);
                cx.notify();
            }
            return;
        }
        if !self.close_panels(cx) {
            return;
        }
        self.close_subviews();
        self.issues.clear_request();
        self.refresh_coupling(cx);
        self.dependencies_mut(DiffSlot::History).dismiss_detail();
        self.subview = subview;
        match subview {
            RepositorySubview::History => {}
            RepositorySubview::PullRequests => self.show_repository_pull_requests(cx),
            RepositorySubview::Stacks => self.load_stacks(None, cx),
            RepositorySubview::Issues => self.refresh_issues(cx),
            RepositorySubview::Insights => {
                self.insights.open();
                self.load_insights(cx);
            }
            RepositorySubview::Dependencies => self.load_dependency_inventory(cx),
        }
        cx.notify();
    }

    fn segment(
        &self,
        id: &'static str,
        label: &'static str,
        active: bool,
        on_click: ClickHandler,
        cx: &mut Context<Self>,
    ) -> Segment {
        Segment {
            id: id.into(),
            label: label.into(),
            active,
            focus: Some(self.toolbar_focus.handle(&id.into(), cx)),
            on_click: matches!(self.state, RepositoryState::Ready(_)).then_some(on_click),
        }
    }

    fn subview_segment(
        &self,
        id: &'static str,
        label: &'static str,
        subview: RepositorySubview,
        cx: &mut Context<Self>,
    ) -> Segment {
        let on_click = Box::new(
            cx.listener(move |this, _: &ClickEvent, _, cx| this.show_subview(subview, cx)),
        );
        self.segment(
            id,
            label,
            self.subview == subview && self.settings.tab().is_none(),
            on_click,
            cx,
        )
    }

    fn view_segments(&self, cx: &mut Context<Self>) -> Vec<Segment> {
        vec![
            self.subview_segment(
                VIEW_HISTORY_ID,
                copy::VIEW_HISTORY,
                RepositorySubview::History,
                cx,
            ),
            self.subview_segment(
                REPO_PR_OPEN_ID,
                copy::VIEW_PRS,
                RepositorySubview::PullRequests,
                cx,
            ),
            self.subview_segment(
                STACK_TOGGLE_ID,
                copy::STACK_TOGGLE,
                RepositorySubview::Stacks,
                cx,
            ),
            self.subview_segment(
                ISSUES_BUTTON_ID,
                copy::ISSUES_TITLE,
                RepositorySubview::Issues,
                cx,
            ),
            self.subview_segment(
                INSIGHTS_OPEN_ID,
                copy::INSIGHTS_OPEN,
                RepositorySubview::Insights,
                cx,
            ),
            self.subview_segment(
                DEPENDENCIES_OPEN_ID,
                copy::DEPENDENCIES_OPEN,
                RepositorySubview::Dependencies,
                cx,
            ),
        ]
    }

    fn toggle_views_menu(&mut self, cx: &mut Context<Self>) {
        self.switcher_menu = None;
        self.toolbar_menu = None;
        self.commands.close();
        self.management.close_branch_form();
        self.views_menu_open = !self.views_menu_open;
        cx.notify();
    }

    fn dismiss_views_menu(&mut self, cx: &mut Context<Self>) {
        self.views_menu_open = false;
        cx.notify();
    }

    fn view_tabs(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let segments = self.view_segments(cx);
        if !compact {
            return segmented_control(segments);
        }
        let (active, rest) = segments.into_iter().partition::<Vec<_>, _>(|segment| segment.active);
        let items = rest
            .into_iter()
            .filter_map(|Segment { id, label, on_click, .. }| {
                on_click.map(|on_click| OverflowItem {
                    id: view_menu_item_id(&id),
                    label,
                    selected: None,
                    on_click,
                })
            })
            .collect();
        let menu = overflow_menu(
            OverflowMenu {
                trigger_id: VIEW_MENU_ID,
                tooltip: copy::VIEW_MENU,
                items,
                open: self.views_menu_open,
                focus: Some(self.toolbar_focus.handle(&VIEW_MENU_ID.into(), cx)),
            },
            Box::new(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_views_menu(cx))),
            cx.listener(|this, _: &MouseDownEvent, _, cx| this.dismiss_views_menu(cx)),
        );
        layout::inline(px(theme::SPACE_8_PX))
            .min_w_0()
            .children((!active.is_empty()).then(|| segmented_control(active)))
            .children(menu)
    }

    pub fn parent_identity(&self) -> (PathBuf, SharedString) {
        (self.path.clone(), self.repository_label.clone())
    }

    pub fn set_parent(&mut self, parent: (PathBuf, SharedString)) {
        self.parent = Some(parent);
    }

    fn parent_link(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (path, label) = self.parent.as_ref()?;
        let target = path.clone();
        let name = label.clone();
        Some(
            div()
                .debug_selector(|| BACK_TO_PARENT_ID.to_owned())
                .flex_shrink_0()
                .child(text_action(
                    BACK_TO_PARENT_ID,
                    copy::back_to_parent(&name),
                    press(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(RepositoryEvent::Open(target.clone()))
                    })),
                ))
                .into_any_element(),
        )
    }

    fn toolbar(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let enabled = matches!(self.state, RepositoryState::Ready(_));
        let repository_panel = self
            .switcher_open(SwitcherMenu::Repository)
            .then(|| self.switcher_panel(SwitcherMenu::Repository, cx));
        let repository = self.switcher_trigger(
            (SwitcherMenu::Repository, true),
            Switcher {
                id: REPOSITORY_SWITCHER_ID.into(),
                glyph: None,
                label: Some(self.repository_label.clone()),
                tooltip: match (self.remote_host.as_deref(), self.shows_path()) {
                    (Some(location), _) => {
                        copy::repository_switcher_tooltip(&self.repository_label, location)
                    }
                    (None, true) => copy::repository_switcher_tooltip(
                        &self.repository_label,
                        &self.path.to_string_lossy(),
                    ),
                    (None, false) => self.repository_label.to_string(),
                }
                .into(),
                accent: false,
                badge: None,
            },
            repository_panel,
            DropdownAlign::Start,
            theme::GRAPH_MENU_WIDTH_PX,
            cx,
        );
        let branch_label = match &self.state {
            RepositoryState::Ready(data) => match data.current_branch() {
                Some(name) => SharedString::from(name.to_owned()),
                None => SharedString::from(copy::BRANCH_DETACHED),
            },
            _ => SharedString::from(copy::BRANCHES_LABEL),
        };
        let branch_tooltip = copy::branch_switcher_tooltip(&branch_label);
        let branch_panel = self
            .switcher_open(SwitcherMenu::Branch)
            .then(|| self.switcher_panel(SwitcherMenu::Branch, cx));
        let branch = self.switcher_trigger(
            (SwitcherMenu::Branch, enabled && !self.ref_actions_pending()),
            Switcher {
                id: BRANCH_SWITCHER_ID.into(),
                glyph: Some(IconName::GitBranch),
                label: Some(branch_label),
                tooltip: branch_tooltip.into(),
                accent: true,
                badge: None,
            },
            branch_panel,
            DropdownAlign::Start,
            theme::GRAPH_MENU_WIDTH_PX,
            cx,
        );
        let start = div()
            .flex()
            .flex_shrink_1()
            .items_center()
            .gap(px(theme::SPACE_8_PX))
            .min_w_0()
            .children(self.parent_link(cx))
            .child(repository)
            .child(branch)
            .child(toolbar_divider())
            .child(self.view_tabs(compact, cx))
            .child(crate::organisms::undo_controls(
                &self.undo,
                self.undo_unavailable_reason(),
                &self.operation_handler(cx),
            ));
        surface(SurfaceVariant::Island)
            .debug_selector(|| REPOSITORY_TOOLBAR_SELECTOR.to_owned())
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(theme::SPACE_8_PX))
            .px(px(theme::SPACE_8_PX))
            .min_h(px(theme::CONTROL_H_LG_PX))
            .child(start)
            .child(self.toolbar_actions(compact, cx))
    }

    fn history_columns(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let found = self.graph.find_hits(self.find.query());
        let scope = self.code_search.scope();
        let files = self.code_search.files().len();
        let find_counter: SharedString = match scope {
            FindScope::Commits if !self.find.query().is_empty() => {
                copy::find_counter(self.find_position(&found), found.len()).into()
            }
            FindScope::Files if files > 0 => {
                copy::find_counter(Some(self.code_search.selected()), files).into()
            }
            FindScope::Commits | FindScope::Files | FindScope::History => SharedString::default(),
        };
        let stepping = match scope {
            FindScope::Commits => !found.is_empty(),
            FindScope::Files => files > 0,
            FindScope::History => false,
        };
        let on_find_key = cx.listener(|this, event: &KeyDownEvent, window, cx| {
            match find_key(&event.keystroke) {
                Some(FindKey::Close) => {
                    cx.stop_propagation();
                    this.clear_find(window, cx)
                }
                Some(FindKey::Step(forward)) => {
                    cx.stop_propagation();
                    match this.code_search.scope() {
                        FindScope::Commits => this.step_find(forward, cx),
                        FindScope::Files => this.submit_file_search(cx),
                        FindScope::History => this.run_code_search(cx),
                    }
                }
                None if this.code_search.scope() == FindScope::Files => {
                    let forward = match event.keystroke.key.as_str() {
                        KEY_DOWN => true,
                        KEY_UP => false,
                        _ => return,
                    };
                    cx.stop_propagation();
                    this.step_results(forward, cx)
                }
                None => {}
            }
        });
        let find_panel = {
            find_bar(
                |trailing| {
                    self.search_field_with(GRAPH_FIND_ID, |state| {
                        adorned_input_field(state, trailing)
                    })
                    .on_key_down(on_find_key)
                },
                layout::inline(layout::COMPACT)
                    .child(
                        mode_pill(
                            COMMIT_SEARCH_SCOPE_ID,
                            copy::COMMIT_SEARCH_SCOPE,
                            scope == FindScope::Commits,
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.select_find_scope(FindScope::Commits, cx)
                            }),
                        )
                        .hint(copy::HISTORY_FIND_PLACEHOLDER),
                    )
                    .child(
                        mode_pill(
                            CODE_SEARCH_FILES_SCOPE_ID,
                            copy::CODE_SEARCH_FILES_SCOPE,
                            scope == FindScope::Files,
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.select_find_scope(FindScope::Files, cx)
                            }),
                        )
                        .hint(copy::CODE_SEARCH_FILES_PLACEHOLDER),
                    )
                    .child(
                        mode_pill(
                            CODE_SEARCH_SCOPE_ID,
                            copy::CODE_SEARCH_SCOPE,
                            scope == FindScope::History,
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.select_find_scope(FindScope::History, cx)
                            }),
                        )
                        .hint(copy::CODE_SEARCH_PLACEHOLDER),
                    ),
                find_counter,
                stepping,
                FindBarHandlers {
                    previous: Box::new(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.step_results(false, cx)),
                    ),
                    next: Box::new(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.step_results(true, cx)),
                    ),
                    close: Box::new(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.clear_find(window, cx)),
                    ),
                },
            )
        };
        let code_reveal: CodeSearchReveal = {
            let entity = entity.clone();
            Rc::new(move |sha: &str, cx: &mut App| {
                entity.update(cx, |view, cx| view.reveal_commit(sha, cx))
            })
        };
        let code_open: CodeSearchOpen = {
            let entity = entity.clone();
            Rc::new(move |position: usize, cx: &mut App| {
                entity.update(cx, |view, cx| view.open_file_match(position, cx))
            })
        };
        let code_panel = self.code_search.has_output().then(|| {
            code_search_panel(&self.code_search, &code_reveal, &code_open, &self.file_hits_scroll)
        });
        let compare_run: CompareRun = Self::view_action(&entity, Self::run_compare_form);
        let compare_close: CompareRun = Self::view_action(&entity, Self::open_compare_form);
        let compare_panel = self.compare_form.is_open().then(|| {
            compare_form_panel(
                self.compare_input(CompareField::Old, cx),
                self.compare_input(CompareField::New, cx),
                self.compare_input(CompareField::Path, cx),
                &self.compare_form,
                &compare_run,
                &compare_close,
            )
        });
        let body = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(code_panel)
            .children(compare_panel)
            .child(
                self.history_scopes
                    .rows
                    .clone()
                    .cached(StyleRefinement::default().flex_1().min_h_0().w_full()),
            );
        let bar = self.centre_bar(find_panel, cx);
        let handle = (!self.sidebar.is_collapsed())
            .then(|| self.split_handle(SPLIT_HANDLE_ID, SplitSide::Sidebar, cx));
        let expanded = self.diff_pane.is_expanded();
        let diff = self.shown_diff();
        let diff_pane_empty = (diff.status() == DiffStatus::Idle
            || (diff.reloads_in_place() && diff.status() == DiffStatus::Ready && diff.is_empty()))
            && self.source.path().is_none();
        let dock = if self.diff_pane.is_closed() || (!expanded && diff_pane_empty) {
            DiffDock::Closed
        } else if expanded {
            DiffDock::Focused
        } else {
            DiffDock::Docked(self.diff_height)
        };
        let inspector_handle = (!self.inspector.is_collapsed())
            .then(|| self.split_handle(INSPECTOR_SPLIT_HANDLE_ID, SplitSide::Inspector, cx));
        let sidebar = self
            .history_scopes
            .sidebar
            .clone()
            .map(|sidebar| sidebar.cached(Self::pane_style(self.sidebar.rendered_width())));
        let detail: Option<AnyView> = if self.shows_working_column() {
            Some(self.history_scopes.working.clone().into())
        } else {
            self.history_scopes.detail.clone().map(Into::into)
        };
        let detail =
            detail.map(|view| view.cached(Self::pane_style(self.inspector.rendered_width())));
        let layout = div().flex().flex_1().min_h_0().children(sidebar).child(split_gutter(handle));
        match &self.shown_stash {
            Some(preview) => layout.child(self.stash_centre(preview, cx)),
            None => layout
                .child(self.workbench(bar, body, dock, cx))
                .child(split_gutter(inspector_handle))
                .children(detail),
        }
    }

    pub(super) fn pane_style(width: f32) -> StyleRefinement {
        StyleRefinement::default().flex_none().w(px(width)).h_full()
    }

    fn issues_inputs(&self) -> IssuesInputs {
        IssuesInputs {
            revisions: [self.issues.mutations(), self.triage.mutations()],
            card: (self.issue_card.open().map(str::to_owned), self.issue_card.anchor()),
            data_revision: self.data_revision,
            subview: self.subview,
            scroll: scroll_bits(&self.issues_scroll),
            clock: relative_bucket(SystemTime::now()),
        }
    }

    fn dependencies_inputs(&self) -> DependenciesInputs {
        DependenciesInputs {
            revision: self.dependencies[DiffSlot::History as usize].mutations(),
            subview: self.subview,
            scroll: scroll_bits(&self.dependency_scroll),
            clock: relative_bucket(SystemTime::now()),
        }
    }

    fn history_rows(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.page_history(cx);
        let entity = cx.entity();
        let found = self.graph.find_hits(self.find.query());
        let on_commit: CommitSelect = {
            let entity = entity.clone();
            Rc::new(
                move |sha: &str, parents: &[String], gesture: SelectionGesture, cx: &mut App| {
                    entity.update(cx, |view, cx| {
                        view.choose_commit(sha, parents.to_vec(), gesture, cx)
                    });
                },
            )
        };
        let on_menu: CommitAction = {
            let entity = entity.clone();
            Rc::new(move |sha: &str, cx: &mut App| {
                entity.update(cx, |view, cx| view.toggle_menu(sha, cx));
            })
        };
        let on_branch_hover: CardHover = Self::hover_action(&entity, Self::hover_branch_card);
        let on_commit_focus: CommitFocus = {
            let entity = entity.clone();
            Rc::new(move |sha: &str, entered: bool, cx: &mut App| {
                entity.update(cx, |view, cx| view.hover_commit(sha, entered, cx));
            })
        };
        let on_commit_reorder: CommitReorder = {
            let entity = entity.clone();
            Rc::new(move |source: &str, target: &str, cx: &mut App| {
                entity.update(cx, |view, cx| view.reorder_commits(source, target, cx));
            })
        };
        let on_ref_act: RefAct = {
            let entity = entity.clone();
            Rc::new(move |entry: &GraphRefView, cx: &mut App| {
                entity.update(cx, |view, cx| view.ref_action(entry, cx));
            })
        };
        let on_uncommitted: UncommittedSelect = {
            let entity = entity.clone();
            Rc::new(move |path: &str, cx: &mut App| {
                entity.update(cx, |view, cx| view.select_worktree(path, cx));
            })
        };
        let on_open_worktree: WorktreeOpen = {
            let entity = entity.clone();
            Rc::new(move |path: &str, cx: &mut App| {
                entity.update(cx, |_, cx| cx.emit(RepositoryEvent::Open(PathBuf::from(path))));
            })
        };
        let on_column: ColumnGestureHandler = {
            let entity = entity.clone();
            Rc::new(move |column: GraphColumn, gesture: ColumnGesture, cx: &mut App| {
                entity.update(cx, |view, cx| view.column_gesture(column, gesture, cx));
            })
        };
        let on_commit_context: ContextRequest = {
            let entity = entity.clone();
            Rc::new(move |sha: &str, position: Point<Pixels>, cx: &mut App| {
                entity.update(cx, |view, cx| view.open_commit_menu(sha, position, cx));
            })
        };
        let card = self.commit_card_view();
        let branch = self.branch_card_view();
        let (on_card_copy, on_issue, on_issue_hover) = self.card_actions(&entity);
        let on_card_hover: CardHover = Self::hover_action(&entity, Self::hover_commit_card);
        let on_card_dismiss: DismissHandler = Self::view_action(&entity, Self::dismiss_commit_card);
        let branch_edit = self.draft_edit_handler(cx);
        let branch_action = self.management_handler(cx);
        let on_insights_toggle: InsightsToggleAction =
            Self::view_action(&entity, Self::toggle_insights);
        let on_insight_pick: BinPick = Self::bind(&entity, Self::pick_insight_bin);
        let on_insight_clear: InsightsClear = Self::view_action(&entity, Self::clear_insights);
        let on_heat_metric: ActionHandler<Option<GraphHeatMetric>> =
            Self::bind(&entity, Self::select_heat_metric);
        let insights = Some(GraphInsightsProps {
            state: &self.graph_insights,
            on_toggle: &on_insights_toggle,
            on_pick: &on_insight_pick,
            on_clear: &on_insight_clear,
            heat: &self.graph_heat,
            on_metric: &on_heat_metric,
        });
        let branch_drop = self.branch_drop_wiring(&entity);
        let branch_target = self.management.branch_form_sha();
        let history = commit_graph(
            &CommitGraph {
                model: &self.graph,
                found: &found,
                scroll: &self.graph_scroll,
                selected: self.graph_selected.as_deref(),
                members: &self.graph_members,
                columns: &self.graph_columns,
                now: epoch_seconds(SystemTime::now()),
                menu: self.graph_menu.as_deref(),
                menu_highlight: self.graph_menu_highlight.index(),
                hover: self.graph_hover.as_ref(),
                card: card.as_ref(),
                branch_card: branch.as_ref(),
                branch_anchor: self.branch_card.anchor(),
                card_anchor: self.card.anchor(),
                card_pinned: self.card.pinned(),
                card_copied: self.card.copied(),
                issue_card_open: self.pill_card.open().is_some(),
                cursor: self.rows_focus.is_focused(window).then(|| self.card.cursor()).flatten(),
                uncommitted_selected: self.selected_worktree(),
                open_pending: self.ref_actions_pending(),
                issue_binding: self.settings.issue_binding(),
                insights,
                heat: &self.graph_heat,
                reorder: self.history_reorder.gate(reorder_block(&self.operations)),
                branch_draft: branch_target.map(|sha| {
                    let draft = BranchNameDraft {
                        name: &self.management.drafts()[PRIMARY_FIELD],
                        focus: &self.management_focus,
                        on_edit: &branch_edit,
                        on_action: &branch_action,
                    };
                    (sha, draft)
                }),
            },
            &CommitGraphHandlers {
                on_select: &on_commit,
                on_menu: &on_menu,
                on_uncommitted: &on_uncommitted,
                on_open_worktree: &on_open_worktree,
                on_column: &on_column,
                on_context: &on_commit_context,
                on_branch: &on_branch_hover,
                on_card: &on_card_hover,
                on_card_dismiss: &on_card_dismiss,
                on_copy: &on_card_copy,
                on_issue: &on_issue,
                on_issue_hover: &on_issue_hover,
                on_act: &on_ref_act,
                on_focus: &on_commit_focus,
                on_reorder: &on_commit_reorder,
                branch_drop: &branch_drop,
            },
        );
        let rows = commit_rows_scope(history, &self.rows_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.rows_focus, cx)
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.graph_key(event, cx)))
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| this.dismiss_commit_card(cx)));
        Some(rows.size_full().into_any_element())
    }

    fn diff_scope(&mut self, _window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(self.diff_surface(cx).size_full().into_any_element())
    }

    fn page_history(&mut self, cx: &mut Context<Self>) {
        let window = scrolled_rows(
            &self.graph_scroll,
            self.graph.display_len(),
            theme::COMMIT_ROW_HEIGHT_PX,
        );
        let viewport = viewport_rows(&self.graph_scroll, theme::COMMIT_ROW_HEIGHT_PX);
        let settled = self.revealing.is_none();
        if self.graph.wants_more(window.end, viewport, self.find.query(), settled) {
            self.load_page(cx);
        } else if settled && self.graph.wants_before(window.start, viewport, self.find.query()) {
            self.load_before(cx);
        }
        self.sync_graph_heat(window, cx);
    }

    fn issues_scope(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.load_more_issues_when_scrolled(cx);
        self.apply_ready_issue_scroll_restore();
        let RepositoryState::Ready(data) = &self.state else {
            return Some(Empty.into_any_element());
        };
        let width = f32::from(window.viewport_size().width) - self.sidebar.rendered_width();
        let panel = self.issues_panel(&data.branches, width, cx).flex_1().min_h_0();
        Some(Self::fixed_subview_body(self.subview, panel).size_full().into_any_element())
    }

    fn pull_requests_scope(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.load_more_pull_requests_when_scrolled(cx);
        let RepositoryState::Ready(data) = &self.state else {
            return Some(Empty.into_any_element());
        };
        let width = crate::views::stage_width(window);
        Some(self.pull_requests_surface(&data.branches, width, cx).into_any_element())
    }

    fn pull_request_detail_scope(
        &mut self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(self.pull_request_detail_surface(cx).into_any_element())
    }

    fn dependencies_scope(
        &mut self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = self.dependencies_panel(cx);
        Some(Self::fixed_subview_body(self.subview, panel).size_full().into_any_element())
    }

    fn subview_body(subview: RepositorySubview, panel: Div) -> Scrollable<Div> {
        div()
            .debug_selector(|| REPOSITORY_SUBVIEW_ID.to_owned())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .scroll_y((REPOSITORY_SUBVIEW_ID, subview as usize))
            .child(panel.flex_1())
    }

    fn fixed_subview_body(subview: RepositorySubview, panel: Div) -> Stateful<Div> {
        div()
            .id((REPOSITORY_SUBVIEW_ID, subview as usize))
            .debug_selector(|| REPOSITORY_SUBVIEW_ID.to_owned())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(panel)
    }

    fn ready(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let content = match self.overlay_stack(cx) {
            Some(overlay) => overlay.into_any_element(),
            None => match self.subview {
                RepositorySubview::History => self.history_columns(cx).into_any_element(),
                RepositorySubview::PullRequests => {
                    self.history_scopes.pull_requests.clone().into_any_element()
                }
                RepositorySubview::Stacks => {
                    Self::fixed_subview_body(self.subview, self.stack_panel(cx)).into_any_element()
                }
                RepositorySubview::Issues => {
                    self.history_scopes.issues.clone().cached(fill_style()).into_any_element()
                }
                RepositorySubview::Insights => {
                    Self::fixed_subview_body(self.subview, self.insights_panel(window, cx))
                        .into_any_element()
                }
                RepositorySubview::Dependencies => {
                    self.history_scopes.dependencies.clone().cached(fill_style()).into_any_element()
                }
            },
        };
        let content = match self.management_overlay(cx) {
            Some(overlay) => div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(content)
                .child(overlay)
                .into_any_element(),
            None => content,
        };
        v_flex().flex_1().min_h_0().gap(px(theme::ISLAND_GAP_PX)).child(content)
    }
}

fn fill_style() -> StyleRefinement {
    StyleRefinement::default().flex_1().min_h_0()
}

fn scroll_bits(handle: &ScrollHandle) -> [u32; 2] {
    let offset = handle.offset();
    [f32::from(offset.x).to_bits(), f32::from(offset.y).to_bits()]
}

fn fill_overlay<E: Styled>(panel: E) -> E {
    panel.flex_1()
}

fn guarded_destructive_overlay(
    panel: Div,
    focus: &FocusHandle,
    cx: &mut Context<RepositoryView>,
    on_cancel_key: impl Fn(&mut RepositoryView, &mut Window, &mut Context<RepositoryView>) + 'static,
) -> AnyElement {
    deferred(modal_frame(panel).trap_focus(focus).on_key_down(cx.listener(
        move |this, event: &KeyDownEvent, window, cx| {
            if is_destructive_dialog_cancel_key(event.keystroke.key.as_str()) {
                on_cancel_key(this, window, cx);
                cx.stop_propagation();
            }
        },
    )))
    .with_priority(1)
    .into_any_element()
}

struct ShownCompare {
    subject: String,
    workdir: Option<WorkdirCompare>,
}

enum WorkdirCompare {
    Commit(String),
    Worktree { path: PathBuf, target: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffSlot {
    History = 0,
    Review = 1,
}

#[derive(Clone, Copy)]
enum DiffDock {
    Closed,
    Focused,
    Docked(f32),
}

impl RepositoryView {
    fn workbench(&self, bar: Div, body: Div, dock: DiffDock, cx: &mut Context<Self>) -> Div {
        let column = surface(SurfaceVariant::Island)
            .debug_selector(|| REPOSITORY_CENTRE_SELECTOR.to_owned())
            .flex_1();
        match dock {
            DiffDock::Focused => column.child(
                self.history_scopes
                    .diff
                    .clone()
                    .cached(StyleRefinement::default().flex_1().min_h_0().w_full()),
            ),
            DiffDock::Closed => column.child(bar).child(body),
            DiffDock::Docked(height) => {
                let handle = self.split_handle(DIFF_RESIZE_HANDLE_ID, SplitSide::Diff, cx);
                let diff = self.history_scopes.diff.clone().cached(
                    StyleRefinement::default().flex_initial().min_h_0().w_full().h(px(height)),
                );
                column.child(bar).child(body).child(handle).child(diff)
            }
        }
    }
}

fn open_summary_from_status(status: &RepositoryStatus) -> shared_types::RepositoryOpenSummary {
    shared_types::RepositoryOpenSummary {
        branch: (!status.detached).then(|| status.head.clone()).flatten(),
        changed_files: status.entries.len() as u32,
    }
}

fn finish_orphaned_history_job(
    job: &Cell<Option<u64>>,
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    cx: &mut AsyncApp,
) {
    let Some(job) = job.take() else {
        return;
    };
    if let Err(error) = jobs.update(cx, |jobs, cx| jobs.discard(job, cx)) {
        deliver_from_task(messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
    }
}

async fn open_and_follow(
    view: &WeakEntity<RepositoryView>,
    messages: &Entity<MessageCentre>,
    saved: RuntimeFuture<SavedGraphView>,
    watching: Option<(RuntimeFuture<WatchBaseline>, RuntimeFuture<HubSubscription>)>,
    cx: &mut AsyncApp,
) {
    let saved = saved.await;
    let Some(entity) = view.upgrade() else {
        return;
    };
    let generation = entity.update(cx, |view, cx| {
        view.open_with_graph_view(saved, cx);
        view.loads.current()
    });
    drop(entity);
    let Some((baseline, watching)) = watching else {
        return;
    };
    let baseline = baseline.await;
    let mut watch = match watching.await {
        Ok(watch) => watch,
        Err(error) => {
            let effect = watch_start_effect(&error);
            if let Some(detail) = effect.toast.clone() {
                deliver_from_task(messages, copy::REPOSITORY_WATCH_FAILED, Some(detail), cx);
            }
            if let Some(entity) = view.upgrade() {
                entity.update(cx, |view, cx| {
                    view.apply_watch_start_failure(generation, &effect, cx);
                    view.settle_watch(true, cx);
                });
            }
            return;
        }
    };
    let reading = view.upgrade().map(|entity| {
        entity.read_with(cx, |view, _| view.runtime.watch_baseline(view.path.clone()))
    });
    let Some(reading) = reading else {
        return;
    };
    let current = reading.await;
    let unchanged = matches!((&baseline, &current), (Ok(before), Ok(now)) if before.holds(now));
    let Some(entity) = view.upgrade() else {
        return;
    };
    entity.update(cx, |view, cx| view.settle_watch(unchanged, cx));
    drop(entity);
    while let Some(event) = watch.events.recv().await {
        let Some(entity) = view.upgrade() else {
            break;
        };
        entity.update(cx, |view, cx| view.apply_watch(event, cx));
    }
}

async fn follow_inspection(
    view: &WeakEntity<RepositoryView>,
    watching: RuntimeFuture<HubSubscription>,
    path: &Path,
    cx: &mut AsyncApp,
) {
    let mut watch = match watching.await {
        Ok(watch) => watch,
        Err(error) => {
            let signal = match watch_start_effect(&error).unavailable {
                Some(reason) => WatchSignal::Unavailable(reason),
                None => WatchSignal::Failed(error.to_string()),
            };
            if let Some(entity) = view.upgrade() {
                entity.update(cx, |view, cx| view.apply_inspection_watch(path, signal, cx));
            }
            return;
        }
    };
    while let Some(event) = watch.events.recv().await {
        let Some(entity) = view.upgrade() else {
            break;
        };
        entity.update(cx, |view, cx| view.apply_inspection_watch(path, WatchSignal::of(event), cx));
    }
}

impl Render for RepositoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        report_syntax_failures(&self.messages, cx);
        let render_started = Instant::now();
        if self.dependency_config_focus_pending {
            self.dependency_config_focus_pending = false;
            window.focus(&self.dependency_config_focus, cx);
        }
        if self.switch_dialog_focus_pending {
            self.switch_dialog_focus_pending = false;
            window.focus(&self.switch_dialog_focus, cx);
        }
        self.sync_searches(window, cx);
        self.sync_source_editor(window, cx);
        self.observe_issue_activation(window, cx);
        if matches!(self.state, RepositoryState::Ready(_)) {
            self.keep_selection_in_view();
            self.graph_columns.set_lane_count(self.graph.lane_count());
            self.graph_columns.set_available(
                f32::from(window.viewport_size().width)
                    - self.sidebar.rendered_width()
                    - self.inspector.rendered_width(),
            );
            self.open_probe.mark(REPOSITORY_FIRST_RENDER_EVENT);
            if !self.graph.is_empty() {
                self.open_probe.rows_rendered();
            }
            if !self.graph.in_flight() && self.revealing.is_none() {
                self.sync_history_job(cx);
            }
        }
        let compact = f32::from(window.viewport_size().width) < theme::TOOLBAR_COMPACT_BELOW_PX;
        self.views_menu_open &= compact;
        let body = match &self.state {
            RepositoryState::Ready(_) => self.ready(window, cx),
            RepositoryState::Loading => repository_loading_body(self.open_preview_summary()),
            RepositoryState::Failed(detail) => self.recovery_body(
                Some(RecoveryNotice {
                    line: copy::REPOSITORY_LOAD_FAILED,
                    detail: Some(detail.clone().into()),
                }),
                REPOSITORY_FAILED_SELECTOR,
                cx,
            ),
            RepositoryState::Unavailable(reason) => self.recovery_body(
                Some(RecoveryNotice {
                    line: copy::REPOSITORY_UNAVAILABLE,
                    detail: Some(unavailable_line(*reason).into()),
                }),
                REPOSITORY_UNAVAILABLE_SELECTOR,
                cx,
            ),
            RepositoryState::Remote => self.remote_body(cx),
        };
        self.composer_focus = None;
        self.settle_context_focus(window, cx);
        self.worktrees_modal.take_focus(window, cx);
        self.discards_modal.take_focus(window, cx);
        self.discard_prompt_modal.take_focus(window, cx);
        self.conflicts_leave.take_focus(window, cx);
        self.submodule_modal.take_focus(window, cx);
        self.revision_browser.take_focus(window, cx);
        self.rebase_modal.take_focus(window, cx);
        self.undo_modal.take_focus(window, cx);
        if self.undo.confirmation.is_none() && self.undo_modal.focus.contains_focused(window, cx) {
            window.focus(&self.root_focus, cx);
        }
        let surface_open = self.surface_open();
        if surface_open && !self.surface_was_open {
            window.focus(&self.root_focus, cx);
        }
        self.surface_was_open = surface_open;
        self.rejected_push.modal.take_focus(window, cx);
        let branch_form_open = self.management.branch_form_open();
        if branch_form_open != self.branch_blur.is_some() {
            if branch_form_open {
                self.branch_blur =
                    Some(cx.on_focus_out(&self.management_focus, window, |this, _, _, cx| {
                        this.management.close_branch_form();
                        cx.notify();
                    }));
            } else {
                self.branch_blur = None;
                if self.management_focus.contains_focused(window, cx) {
                    window.focus(&self.root_focus, cx);
                }
            }
        }
        let entity = cx.entity();
        let (_, on_issue, _) = self.card_actions(&entity);
        let issue_card = self.issue_card_host(&entity, &on_issue);
        let account_modal = self.account_modal(window, cx);
        let view = div()
            .debug_selector(|| REPOSITORY_VIEW_SELECTOR.to_owned())
            .key_context(self.key_context(window, cx))
            .track_focus(&self.root_focus)
            .on_action(cx.listener(|this, _: &crate::shortcuts::UndoRepository, _, cx| {
                this.start_undo(false, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::shortcuts::RedoRepository, _, cx| {
                this.start_undo(true, cx)
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let handled = if event.keystroke.key == KEY_ESCAPE {
                    this.close_topmost_surface(cx)
                } else {
                    this.switcher_key(&event.keystroke, cx)
                        || this.worktrees_key(&event.keystroke, window, cx)
                };
                if handled {
                    cx.stop_propagation();
                }
            }))
            .capture_action(
                cx.listener(|this, _: &MoveUp, _, cx| this.step_list(PaletteStep::Previous, cx)),
            )
            .capture_action(
                cx.listener(|this, _: &MoveDown, _, cx| this.step_list(PaletteStep::Next, cx)),
            )
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                this.dismiss_context_on_scroll(cx);
                this.dismiss_ticket_card(cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            .gap(px(theme::ISLAND_GAP_PX))
            .bg(rgb(theme::palette().background))
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag_to(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_drag(cx)),
            )
            .child(self.toolbar(compact, cx))
            .children(self.operations_toolbar(cx))
            .children(self.management_toolbar(cx))
            .child(body)
            .children(self.git_undo_modal(cx))
            .children(self.rejected_push_modal(cx))
            .children(self.discard_modal(cx))
            .children(self.dependency_config_modal(cx))
            .children(self.switch_dialog_modal(cx))
            .children(self.preview_form(&Self::preview_handler(&cx.entity())))
            .children(self.workers_modal(cx))
            .children(self.worktrees_modal(cx))
            .children(self.discards_modal(cx))
            .children(self.discards_delete_modal(cx))
            .children(self.discard_prompt_modal(cx))
            .children(self.conflicts_leave_modal(cx))
            .children(self.submodule_modal(cx))
            .children(self.revision_browser_modal(cx))
            .children(self.context_panel(window, cx))
            .children(account_modal)
            .children(issue_card);
        if let Some(clock) = self.open_probe.first_page_clock() {
            clock.emit_render(render_started.elapsed());
        }
        view
    }
}

struct SwitcherEntry {
    glyph: IconName,
    title: SharedString,
    detail: Option<SharedString>,
    tooltip: SharedString,
    meta: Option<&'static str>,
    pick: SwitcherPick,
}

enum SwitcherPick {
    Repository(String),
    Branch(GraphRefView),
    Remote,
}

struct SwitcherSpec {
    trigger: &'static str,
    title: &'static str,
    placeholder: &'static str,
    empty: &'static str,
}

fn switcher_spec(menu: SwitcherMenu) -> SwitcherSpec {
    match menu {
        SwitcherMenu::Repository => SwitcherSpec {
            trigger: REPOSITORY_SWITCHER_ID,
            title: copy::SWITCH_REPOSITORY,
            placeholder: copy::REPOSITORY_SEARCH_PLACEHOLDER,
            empty: copy::RECENT_EMPTY,
        },
        SwitcherMenu::Branch => SwitcherSpec {
            trigger: BRANCH_SWITCHER_ID,
            title: copy::GRAPH_REF_MENU_SWITCH,
            placeholder: copy::BRANCH_SEARCH_PLACEHOLDER,
            empty: copy::NO_BRANCHES,
        },
        SwitcherMenu::Remotes => SwitcherSpec {
            trigger: REMOTES_SWITCHER_ID,
            title: copy::REMOTES_SWITCHER_TOOLTIP,
            placeholder: copy::REMOTES_SEARCH_PLACEHOLDER,
            empty: copy::NO_REMOTES,
        },
    }
}

fn term_matches(term: &str, values: &[&str]) -> bool {
    values.iter().any(|value| value.to_lowercase().contains(term))
}
