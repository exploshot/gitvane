use crate::messages::{
    MessageCentre, MessageKey, MessageKind, MessageSeverity, deliver_from_task, push_failure,
    push_note, report_syntax_failures,
};
use crate::model::{RepositoryKind, WriteAction};
use crate::molecules::content_layout as layout;
use crate::organisms::{Modal, modal, modal_around};
use crate::views::bind;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use shared_types::repository_insights::GraphHeatMetric;

use engine_git::{RepositoryWatchImpact, StagePathspecWarning};
use gitvane_terminal::TerminalLinkKind;
use gpui::prelude::*;
use gpui::{
    AnyElement, AnyView, App, AsyncApp, ClickEvent, Context, Div, Empty, Entity, EventEmitter,
    FocusHandle, KeyContext, KeyDownEvent, Keystroke, ListAlignment, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollEvent, ScrollHandle,
    SharedString, Stateful, StyleRefinement, Subscription, Task, WeakEntity, Window, div, px, rgb,
};
use gpui_component::input::{MoveDown, MoveEnd, MoveHome, MoveUp};
use shared_errors::{Error, Result};
use shared_types::{
    AgentRunId, CommitIdentity, DiffFile, DiffFileSummary, DiffLine, DiffScope, DiffTarget,
    GraphPage, MessageInsights, MissingContents, RebaseStepMessage, RefKind, RepositoryStatus,
    RepositoryUnavailableReason, StashEntry, WorkingFileRead, WorkingFileSave, Worktree,
    WorktreeStateRead, WorktreeUnavailableReason,
};
use workspace_runtime::commit_diff::commit_diff_target;
use workspace_runtime::history_reveal::RevealOutcome;
use workspace_runtime::jobs::JobLane;
use workspace_runtime::lore::LoreRepository;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::repository_watch::RepositoryWatchEvent;
use workspace_runtime::repository_watch_hub::HubSubscription;

use gitvane_core::new_pull_request::PullRequestOffer;

use self::history_detail::HistoryDetail;
use self::history_sidebar::HistorySidebar;
use self::modal_focus::ModalFocus;
use super::pull_request_text::{PullRequestTextEditor, PullRequestTextHost};
use crate::atoms::{
    ActionHandler, ClickHandler, CodeEditor, FocusRing, IconButtonKind, IconName, IconSize,
    RunOpen, ScrollRegion, SearchInput, SurfaceVariant, TextInput, TooltipExt, adorned_input_field,
    counted_input_field, flow_width_px, icon_button, icon_sized, jump_to_row, keep_top, muted_text,
    press, press_if, reveal_row, reveal_row_covered, scrolled_rows, scrolled_top, secondary_button,
    split_gutter, split_pane_handle, surface, text_action, text_input, toolbar_divider,
    viewport_rows,
};
use crate::copy;
use crate::element_ids::{
    AGENTS_OPEN_ID, BACK_TO_PARENT_ID, BRANCH_SWITCHER_ID, CI_OPEN_ID, CODE_SEARCH_FILES_SCOPE_ID,
    CODE_SEARCH_OVERLAY_ID, CODE_SEARCH_SCOPE_ID, COMMIT_FILTER_SCOPE_ID, COMMIT_SEARCH_SCOPE_ID,
    COMPARE_FILES_ID, COMPARE_NEW_INPUT_ID, COMPARE_OLD_INPUT_ID, COMPARE_PATH_INPUT_ID,
    COMPOSER_DESCRIPTION_ID, COMPOSER_STEP_MESSAGE_ID, COMPOSER_SUMMARY_ID, DEPENDENCIES_OPEN_ID,
    DEPENDENCIES_SEARCH_ID, DIFF_RESIZE_HANDLE_ID, DISCARD_CONFIRMATION, GRAPH_FIND_ID,
    HISTORY_ACTIONS_ID, HISTORY_BISECT_MENU_ID, HISTORY_COMPARE_FORM_MENU_ID, HISTORY_COMPARE_ID,
    HISTORY_PURGE_MENU_ID, HISTORY_ROWS_SCOPE_ID, INSIGHTS_OPEN_ID, INSPECTOR_SPLIT_HANDLE_ID,
    ISSUES_BUTTON_ID, KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_TAB, KEY_UP, PANEL_MODAL_SCROLL_ID,
    PANEL_MODAL_SELECTOR, REMOTES_SWITCHER_ID, REPO_PR_OPEN_ID, REPO_PR_SEARCH_ID,
    REPOSITORY_DASHBOARD_ID, REPOSITORY_FAILED_SELECTOR, REPOSITORY_OPEN_ID, REPOSITORY_OVERLAY_ID,
    REPOSITORY_SUBVIEW_ID, REPOSITORY_SWITCHER_ID, REPOSITORY_TOOLBAR_SELECTOR,
    REPOSITORY_UNAVAILABLE_SELECTOR, REVISION_BROWSER_MENU_ID, SPLIT_HANDLE_ID, STACK_TOGGLE_ID,
    SWITCHER_SEARCH_ID, VIEW_HISTORY_ID, VIEW_MENU_ID, WORKING_DISCARDS_OPEN_ID, WORKING_FILTER_ID,
    WORKING_PANEL_SELECTOR, compare_file_id, hunk_clear_id, hunk_discard_id, hunk_stage_id,
    hunk_unstage_id, is_destructive_dialog_cancel_key, view_menu_item_id,
};
use crate::instrumentation::{
    REPOSITORY_APPLY_LOAD_EVENT, REPOSITORY_FIRST_RENDER_EVENT, REPOSITORY_LOAD_SUBMITTED_EVENT,
    REPOSITORY_PAGE_RESULT_EVENT, REPOSITORY_PREVIEW_APPLIED_EVENT, REPOSITORY_REFS_LOADED_EVENT,
    RepositoryOpenProbe,
};
use crate::jobs::{
    BackgroundJobs, JobOutcome, SUPERSEDED_RETRY_LIMIT, is_cancelled, is_live_duplicate,
    is_scheduler_shutdown, is_superseded, track, track_read,
};
use crate::model::NewPullRequestForm;
use crate::model::UnsavedWork;
use crate::model::times::{epoch_seconds, relative_bucket};
use crate::model::{
    AgentMarks, ChangesTarget, ContextCommand, GRAPH_HEAT_REQUEST_DELAY, GraphHeat, HeatRequest,
    MarkPlan,
};
use crate::model::{
    AskStep, BRANCH_CONTAINS_DEBOUNCE, BranchReviewModel, ChangeCounts, CheckEffect, CiViewAction,
    CodeSearchEffect, CodeSearchModel, CommandAction, CommandPalette, CommandsModel, CommitCard,
    CommitDrafts, CommitHeader, CommitMoment, CommitSelection, CommitSuggestionModel, CompareBasis,
    CompareField, CompareFiles, CompareForm, ComposerField, ComposerModel, ConflictsModel,
    ContainsFilter, ContextAction, ContextIntent, ContextLoad, DependencyConfigDialog,
    DependencyInsightsModel, DetailEffect, DetailModel, DiffEffect, DiffLayout, DiffMode,
    DiffModel, DiffPane, DiffStatus, DiscardTarget, DivergenceKey, ExplainModel, ExplainOutcome,
    ExplainTarget, FileLocation, FileState, FindScope, FindState, GraphColumn, GraphColumns,
    GraphInsights, GraphModel, GraphRefAction, GraphRefView, GraphStatus, HighlightStep,
    HistoryPurgeModel, HistoryReorder, HoverTrack, HunkAction as HunkKind, InsightsModel,
    IssuePill, IssueTicket, IssuesModel, LfsDownloadTarget, LineAnchor, Listing, LoadEffect,
    LoadGate, LocalReviewAction, LocalReviewModel, LocalReviewTab, ManagementAction,
    ManagementModel, ManagementTab, MenuAction, MenuChoice, MenuHighlight, OperationAction,
    OperationsModel, OutboxList, OwnershipGapsModel, PRIMARY_FIELD, PageEffect, PageRequest,
    PullRequestKey, PullRequestKeys, PurgeAction, RangeSummary, RebaseDraft, RefRowKind,
    RefRowView, RefSection, RefSectionKind, ReleaseModel, RemoteHostState, RepositoryData,
    RepositoryPullRequestsModel, RepositorySettingsAction, RepositorySettingsModel,
    RepositorySettingsTab, RepositoryShortcut, RepositorySubview, RepositorySurface,
    RepositorySurfaces, ReviewPanes, ReviewTarget, RowView, SavedRow, SectionStates,
    SelectionChecks, SelectionGesture, SourceEditModel, SourceEffect, SourcePhase, SplitDrag,
    SplitLayout, SplitSide, StackModel, StackPlanModel, StashCommand, StashDropPrompt,
    StashDropStep, StashPart, StashPreview, SwitchDialogState, SwitcherMenu, TaskBase,
    ToolbarAction, ToolbarMenu, ToolbarReadiness, ToolbarSpace, WatchStartEffect, WorkingEffect,
    WorkingGroup, WorkingMutation, WorkingStatus, WorkingTreeModel, WorktreeFailure,
    WorktreeHealth, WorktreeReadout, WorktreeRowView, commit_prefix, contains_revision,
    current_worktree, log_filter, message_notices, next_hit, reorder_block, row_scroll_offset_px,
    saved_view_id, short_oid, sidebar_sections, stash_label, unavailable_line, watch_start_effect,
    with_run_titles, with_saved_views, with_worktree_overlaps, with_worktree_readouts,
    worktree_overlap_hints, worktree_rows, worktree_status_targets, worktree_unavailable_line,
};
use crate::model::{
    BisectBarAction, BisectBarView, BisectCommitRef, BisectMarks, BisectModel, BisectPreviewAction,
    BisectResultAction, BisectResultView, BisectStopStage, CommitPullRequestsOutcome, bisect_bar,
    bisect_marks, bisect_result, bisect_verdict_label, own_bisect_worktree_paths, primary_bisect,
};
use crate::model::{
    ComposerAction, Revised, Unavailable, diff_read, discard_capture, discard_summary,
    save_required_mutation,
};
use crate::model::{SidebarEdit, SidebarFocus, SidebarLayout, TAG_REF_PREFIX};
use crate::molecules::{
    BranchNameDraft, CentreTabView, ColumnGesture, ColumnGestureHandler, ContextRequest,
    DialogFocus, DismissHandler, DropdownAlign, FindBarHandlers, FindKey, GapAction,
    InsightsToggleAction, OverflowItem, OverflowMenu, PanelWidth, Segment, Switcher,
    SwitcherChoice, SwitcherPanel, TicketLinks, centre_bar, centre_tab, choice_row, dropdown_host,
    find_bar, find_key, hunk_actions, menu_row, mode_pill, open_on_arrows, overflow_menu,
    reason_menu_row, segmented_control, switcher_button, switcher_dropdown, switcher_item_id,
    tab_track, windowed_file_selector,
};
use crate::organisms::unsent_confirmation;
use crate::organisms::{
    AgentMarkers, BinPick, BlameTools, CardHover, CloseAction, CodeSearchOpen, CodeSearchReveal,
    CommandHandler, CommandPanelState, CommitAction, CommitFocus, CommitGraph, CommitGraphHandlers,
    CommitReorder, CommitSelect, CommitSuggestionState as CommitSuggestionUi, CompareRun,
    ConflictScrolls, ContextHost, DependencyLens, DetailIntent, DiffTools, DiffViewer,
    ExplainModalAction, ExplainNavigate, FileText, FocusAction, GraphInsightsProps, HunkAction,
    HunkStepAction, InsightsClear, LayoutAction, LfsDownloadAction, LineAction, MenuHandler,
    ModeAction, RecoveryHandlers, RecoveryNotice, RefAct, Relation, SourceActions, SourceEditor,
    StashPage, ToolbarHandler, ToolbarHandlers, ToolbarState, UncommittedSelect, WorkingActions,
    WorkingGroupAction, WorkingRowAction, WorkingRowContext, WorkingRowHover, WorkingTree,
    WorktreeOpen, ai_help_consent_dialog, code_meaning_consent_dialog, code_search_panel,
    commit_graph, commit_rows_scope, compare_form_panel, consequence_confirmation, diff_viewer,
    explain_answer_modal, repository_loading_body, repository_recovery, repository_toolbar_actions,
    revert_hunk_action, source_editor, stash_page, step_hunk, working_tree,
};
use crate::runtime::{
    DeferredListings, RepositoryRuntime, RuntimeFuture, SavedGraphView, StatusRequest, both_started,
};
use crate::shortcuts::{
    REPOSITORY_CONTEXT, ShortcutRegistry, TAB_OWNER_CONTEXT, TEXT_FIELD_CONTEXT,
};
use crate::theme;
use crate::views::BlameHost;
use crate::views::agents::AgentsView;
use crate::views::diff_images::DiffMediaHost;
use crate::views::scoped_view::ScopedView;
use gpui_base::{h_flex, v_flex};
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
const REPOSITORY_UNAVAILABLE_GROUP: &str = "repository-unavailable";
const WORKING_STATS_GROUP_SUFFIX: &str = ":working-stats";
const SECONDS_PER_MINUTE: i32 = 60;

#[macro_use]
mod forward;
mod amend_notices;
mod automatic_fetch;
mod bisect;
mod code_index;
mod code_notes;
mod commands;
mod commit_card;
mod commit_dock;
mod commit_drafts;
mod commit_suggestion;
mod comparison;
mod context_menu;
mod diff_loading;
mod local_fit;
use diff_loading::DiffReading;
mod graph_navigation;
mod loading;
mod pane_layout;
mod rendering;
mod stash_preview;
mod switcher;
mod working_changes;
mod worktree_status;
use context_menu::ContextReturn;
mod branch_review;
mod ci;
mod coupling;
mod dependencies;
mod dependency_tab;
mod diff_pane;
pub(super) mod discard;
mod discards_modal;
mod explain;
mod file_blame;
mod history_detail;
mod history_purge;
mod history_sidebar;
mod host;
mod insights;
mod integrations;
mod issue_pill;
mod issues;
mod lfs_push;
mod local_review;
mod management;
pub(crate) mod modal_focus;
mod new_pull_request;
pub(super) mod operations;
mod ownership;
mod palette;
mod pin;
mod pull_requests;
mod ref_menu;
mod rejected_push;
mod release;
mod revision_browser;
mod searches;
mod settings;
mod sidebar;
mod sidebar_layout;
mod split_changes;
mod split_suggestion;
mod stack;
mod stack_plan;
mod submodule_form;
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
    OpenAiHelpSettings,
    GiveToAgent(IssueTicket),
    TicketDescribed { repository: PathBuf, key: String, description: Option<Option<String>> },
    SubviewChanged,
    OpenReview(ReviewTarget),
    OpenChecks(ReviewTarget),
    OpenAgentRun(AgentRunId),
    RunAgentOnWorktree(TaskBase),
    OpenTerminal(PathBuf),
    WorktreeRemoving(PathBuf),
    OpenSavedPullRequestView(String),
    WorkingTreeChanged,
    Pushed(PushedRef),
    Cleared,
    Kept,
    Discarded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushedRef {
    pub common_directory: PathBuf,
    pub remote_name: String,
    pub head_oid: String,
    pub branch: String,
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
    clock: i64,
}

#[derive(Default)]
pub(super) struct OpenRepositories(HashMap<PathBuf, gpui::WeakEntity<RepositoryView>>);

impl gpui::Global for OpenRepositories {}

pub struct RepositoryView {
    history_scopes: HistoryScopes,
    scroll_anchor: Option<ScrollAnchor>,
    pub(super) runtime: RepositoryRuntime,
    pub(super) path: PathBuf,
    pub(super) messages: Entity<MessageCentre>,
    pub(super) jobs: Entity<BackgroundJobs>,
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
    lore: bool,
    open_preview: Option<shared_types::RepositoryOpenSummary>,
    open_summary_sent: Option<shared_types::RepositoryOpenSummary>,
    open_summary_save: Rc<RefCell<WriteQueue<shared_types::RepositoryOpenSummary>>>,
    status_save: Rc<RefCell<WriteQueue<shared_types::RepositoryStatus>>>,
    head_follow: Option<String>,
    history_worktrees: Listing<Vec<Worktree>>,
    reload_everything: bool,
    working_unread: bool,
    background: bool,
    held_impact: RepositoryWatchImpact,
    open_probe: RepositoryOpenProbe,
    divergence_loads: LoadGate,
    divergence_requested: Vec<DivergenceKey<String>>,
    branch_protection: Option<((shared_types::RemoteEntry, String), Option<bool>)>,
    branch_protection_loads: LoadGate,
    selection_checks: SelectionChecks,
    filter: String,
    selected: Option<String>,
    shown_stash: Option<StashPreview>,
    graph: GraphModel,
    graph_scroll: ScrollHandle,
    graph_covered_px: f32,
    graph_viewport_px: f32,
    reveal_generation: u64,
    reveal_retries: u32,
    abandoned_reloads: u32,
    revealing: Option<String>,
    history_job: Rc<Cell<Option<u64>>>,
    find: FindState,
    graph_insights: GraphInsights,
    graph_heat: GraphHeat,
    agent_marks: AgentMarks,
    files_focus: FocusHandle,
    graph_selected: Option<String>,
    graph_members: CommitSelection,
    shallow: bool,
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
    compare_asked: Option<(String, String, Option<String>)>,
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
    graph_hover: HoverTrack,
    subview: RepositorySubview,
    history_menu_open: bool,
    open_row_menu: Option<&'static str>,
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
    ref_focus: FocusHandle,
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
    conflicts_leave_resumes: bool,
    confirming_discard: bool,
    working: WorkingTreeModel,
    inspected: Option<InspectedWorktree>,
    inspected_working: WorkingTreeModel,
    worktree_counts: BTreeMap<String, WorktreeReadout>,
    worktree_touched: BTreeMap<String, BTreeSet<String>>,
    worktree_overlaps: BTreeMap<String, String>,
    worktree_health: WorktreeHealth,
    flights: BTreeMap<LoadKind, (u64, Task<()>)>,
    background_loads: BTreeMap<u64, Task<()>>,
    pending: BTreeSet<LoadKind>,
    watch_settled: bool,
    working_early: bool,
    worktree_queue: VecDeque<String>,
    coupling_paths: Vec<String>,
    ownership: OwnershipGapsModel,
    ownership_subscription: Option<crate::runtime::index_ready::IndexSubscription>,
    noticed: NoticedComposer,
    commit_prefix: Option<String>,
    subject_limit: Option<usize>,
    guided_subject: Option<String>,
    working_scroll: ScrollHandle,
    working_side: Option<WorkingGroup>,
    status_request: StatusRequest,
    quiet_reads: Option<Task<()>>,
    pending_file: Option<SharedString>,
    draft_path: PathBuf,
    draft_kept: bool,
    commit_stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    draft_saved: Option<store::CommitDraft>,
    draft_save: Rc<RefCell<WriteQueue<Option<store::CommitDraft>>>>,
    pending_terminal_link: Option<(TerminalLinkKind, PathBuf)>,
    pending_discard: Option<DiscardTarget>,
    discard_prompt: Option<crate::model::DiscardSaveRequired>,
    discard_prompt_modal: modal_focus::ModalFocus,
    composer: ComposerModel,
    commit_suggestion: CommitSuggestionModel,
    commit_suggestion_prepared: Option<gitvane_core::ai_help::AiHelpPreparedRequest>,
    commit_suggestion_cancel: Option<tokio::sync::watch::Sender<bool>>,
    commit_suggestion_focus: FocusHandle,
    local_review_send: ModalFocus,
    commit_suggestion_file_scroll: ScrollHandle,
    explain: ExplainModel,
    explain_prepared: Option<gitvane_core::explain::PreparedExplainRequest>,
    explain_cancel: Option<tokio::sync::watch::Sender<bool>>,
    explain_focus: FocusHandle,
    explain_file_scroll: ScrollHandle,
    code_consent: Option<gitvane_core::ai_help::AiHelpConsentQuestion>,
    code_consent_focus: FocusHandle,
    ai_help_off: Option<bool>,
    source: SourceEditModel,
    file_gate: LoadGate,
    file_content: FileState,
    source_editor: Option<CodeEditor>,
    drafts: Rc<RefCell<CommitDrafts>>,
    discard_focus: FocusHandle,
    rules_focus: FocusHandle,
    composer_focus: Option<ComposerField>,
    step_edit: Option<RebaseStepMessage>,
    rebase_modal: modal_focus::ModalFocus,
    integration_modal: modal_focus::ModalFocus,
    bisect: BisectModel,
    bisect_marks_cache: BisectMarks,
    bisect_preview_modal: modal_focus::ModalFocus,
    bisect_result_modal: modal_focus::ModalFocus,
    bisect_tested_scroll: ScrollHandle,
    bisect_stop_modal: modal_focus::ModalFocus,
    bisect_run_modal: modal_focus::ModalFocus,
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
    confirming_stash: Option<StashDropPrompt>,
    lfs_consent: Option<crate::organisms::LfsConsent>,
    lfs_push_consent: Option<crate::organisms::LfsConsent<(PathBuf, lfs_push::LfsResend)>>,
    inspector: SplitLayout,
    pull_request_detail: SplitLayout,
    review_panes: ReviewPanes,
    diff_height: f32,
    diff_height_saved: f32,
    sidebar_width_saved: f32,
    inspector_width_saved: f32,
    commit_dock: SplitLayout,
    commit_dock_saved: SplitLayout,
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
    conflict_pause: Option<Task<()>>,
    conflict_write: Option<tokio::sync::watch::Receiver<()>>,
    conflicts_may_be_kept: bool,
    undo: crate::model::UndoModel,
    fetch_status_read: crate::model::CoalescedRead,
    undo_modal: modal_focus::ModalFocus,
    local_pull_request_modal: modal_focus::ModalFocus,
    new_pull_request: NewPullRequestForm,
    new_pull_request_modal: modal_focus::ModalFocus,
    pull_request_after_push: Option<PullRequestOffer>,
    pull_request_text: PullRequestTextEditor,
    pull_request_naming: crate::molecules::DialogFocus,
    management: ManagementModel,
    fetch_choices: BTreeMap<String, shared_types::automatic_fetch::AutomaticFetchChoice>,
    ci: ci::CiView,
    insights: InsightsModel,
    insights_subscription: Option<crate::runtime::index_ready::IndexSubscription>,
    dependencies: [Revised<DependencyInsightsModel>; 2],
    dependency_refresh_subscribed: bool,
    dependency_policy_focus: FocusRing,
    dependency_scroll: ListState,
    dependency_config: Option<DependencyConfigDialog>,
    dependency_config_generation: u64,
    dependency_config_focus: FocusHandle,
    dependency_config_focus_pending: bool,
    dependency_table_focus: FocusHandle,
    switch_dialog: Option<SwitchDialogState>,
    switch_dialog_focus: FocusHandle,
    switch_dialog_focus_pending: bool,
    history_purge: HistoryPurgeModel,
    history_purge_scroll: ScrollHandle,
    release: ReleaseModel,
    branch_review: BranchReviewModel,
    stack: StackModel,
    pr_stack: crate::model::ReviewStackNav,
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
    agents: Option<Entity<AgentsView>>,
    run_titles: HashMap<String, String>,
    pub(super) repository_pull_requests: RepositoryPullRequestsModel,
    pub(super) preview_host: Entity<super::pull_request_preview::PullRequestPreviewHost>,
    outbox: OutboxList,
    local_review: LocalReviewModel,
    pull_requests_focus: FocusHandle,
    list_keys: PullRequestKeys,
    working_keys: PullRequestKeys,
    management_focus: FocusHandle,
    worktrees_modal: worktrees_modal::WorktreesModalState,
    discards_modal: discards_modal::DiscardsModalState,
    split: split_changes::SplitDialog,
    code_notes: code_notes::CodeNotesState,
    local_fit: local_fit::LocalFitState,
    issue_branch: Option<(workspace_runtime::mutations::MutationOperation, FocusHandle)>,
    submodule_modal: modal_focus::ModalFocus,
    page_focus: DialogFocus,
    form_focus: DialogFocus,
    rejected_push: rejected_push::RejectedPushState,
    revision_browser: revision_browser::RevisionBrowserState,
    workers: workers::WorkersState,
    account_emails_failure_reported: bool,
    _watching: Task<()>,
}

impl EventEmitter<RepositoryEvent> for RepositoryView {}

impl RepositoryView {
    pub fn common_directory(&self) -> Option<&Path> {
        match &self.state {
            RepositoryState::Ready(data) => data.common_directory.as_deref(),
            _ => None,
        }
    }
}

impl Drop for RepositoryView {
    fn drop(&mut self) {
        self.close_inspection();
        self.keep_draft();
        self.bisect.run.request_stop();
    }
}

impl RepositoryView {
    pub(crate) fn keep_draft(&mut self) {
        let path = self.shown_path();
        let mut drafts = self.drafts.borrow_mut();
        drafts.hand_over(&path, &mut self.commit_suggestion);
        drafts.keep(path, &self.composer);
    }

    pub(super) fn pane_style(width: f32) -> StyleRefinement {
        StyleRefinement::default().flex_none().w(px(width)).h_full()
    }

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
        let lore = !remote && LoreRepository::at(&path).is_some();
        let followed = messages.clone();
        let mut composer = ComposerModel::default();
        if let Some(draft) = drafts.borrow_mut().take(&path) {
            composer = draft;
        }
        let mut commit_suggestion = CommitSuggestionModel::default();
        drafts.borrow_mut().take_back(&path, &mut commit_suggestion);
        let preview_host = cx.new(|cx| {
            super::pull_request_preview::PullRequestPreviewHost::new(
                runtime.clone(),
                path.clone(),
                Default::default(),
                None,
                messages.clone(),
                jobs.clone(),
                cx,
            )
        });
        cx.observe(&preview_host, |_, _, cx| cx.notify()).detach();
        cx.on_app_quit(|view, _| {
            view.flush_commit_draft();
            view.finish_conflict_writes()
        })
        .detach();
        cx.observe_self(Self::persist_commit_draft).detach();
        let mut view = Self {
            history_scopes: HistoryScopes::new(&cx.entity(), &messages, cx),
            runtime,
            draft_path: path.clone(),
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
            lore,
            open_preview: None,
            open_summary_sent: None,
            open_summary_save: Rc::default(),
            status_save: Rc::default(),
            head_follow: None,
            history_worktrees: Listing::Pending,
            reload_everything: false,
            working_unread: false,
            background: false,
            held_impact: RepositoryWatchImpact::default(),
            open_probe: RepositoryOpenProbe::start(),
            divergence_loads: LoadGate::default(),
            divergence_requested: Vec::new(),
            branch_protection: None,
            branch_protection_loads: LoadGate::default(),
            selection_checks: SelectionChecks::default(),
            filter: String::new(),
            selected: None,
            shown_stash: None,
            graph: GraphModel::default(),
            graph_scroll: ScrollHandle::new(),
            graph_covered_px: 0.0,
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
            agent_marks: AgentMarks::default(),
            files_focus: cx.focus_handle().tab_stop(true),
            graph_selected: None,
            graph_members: CommitSelection::default(),
            shallow: false,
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
            compare_asked: None,
            card: CommitCard::default(),
            issue_card: CommitCard::default(),
            pill_card: CommitCard::default(),
            branch_card: CommitCard::default(),
            issue_pill: IssuePill::default(),
            dependency_card: CommitCard::default(),
            blame_card: CommitCard::default(),
            stack_pr_card: CommitCard::default(),
            rows_focus: cx.focus_handle().tab_stop(true),
            graph_menu: None,
            graph_menu_highlight: MenuHighlight::default(),
            graph_hover: HoverTrack::default(),
            subview: RepositorySubview::default(),
            history_menu_open: false,
            open_row_menu: None,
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
            ref_focus: cx.focus_handle(),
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
            conflicts_leave_resumes: false,
            confirming_discard: false,
            working: WorkingTreeModel::default(),
            inspected: None,
            inspected_working: WorkingTreeModel::default(),
            worktree_counts: BTreeMap::new(),
            worktree_touched: BTreeMap::new(),
            worktree_overlaps: BTreeMap::new(),
            worktree_health: WorktreeHealth::default(),
            flights: BTreeMap::new(),
            background_loads: BTreeMap::new(),
            pending: BTreeSet::new(),
            watch_settled: remote || lore,
            working_early: false,
            worktree_queue: VecDeque::new(),
            coupling_paths: Vec::new(),
            ownership: OwnershipGapsModel::default(),
            ownership_subscription: None,
            noticed: NoticedComposer::QUIET,
            commit_prefix: None,
            subject_limit: None,
            guided_subject: None,
            working_scroll: ScrollHandle::new(),
            working_side: None,
            status_request: StatusRequest::Passive,
            quiet_reads: None,
            pending_file: None,
            draft_kept: false,
            commit_stop: None,
            draft_saved: None,
            draft_save: Rc::default(),
            pending_terminal_link: None,
            pending_discard: None,
            discard_prompt: None,
            discard_prompt_modal: modal_focus::ModalFocus::new(cx),
            composer,
            commit_suggestion,
            commit_suggestion_prepared: None,
            commit_suggestion_cancel: None,
            commit_suggestion_focus: cx.focus_handle(),
            local_review_send: ModalFocus::new(cx),
            commit_suggestion_file_scroll: ScrollHandle::new(),
            explain: ExplainModel::default(),
            explain_prepared: None,
            explain_cancel: None,
            explain_focus: cx.focus_handle(),
            explain_file_scroll: ScrollHandle::new(),
            code_consent: None,
            code_consent_focus: cx.focus_handle(),
            ai_help_off: None,
            source: SourceEditModel::default(),
            file_gate: LoadGate::default(),
            file_content: FileState::default(),
            source_editor: None,
            drafts,
            discard_focus: cx.focus_handle(),
            rules_focus: cx.focus_handle(),
            composer_focus: None,
            step_edit: None,
            rebase_modal: modal_focus::ModalFocus::new(cx),
            integration_modal: modal_focus::ModalFocus::new(cx),
            bisect: BisectModel::default(),
            bisect_marks_cache: BisectMarks::default(),
            bisect_preview_modal: modal_focus::ModalFocus::new(cx),
            bisect_result_modal: modal_focus::ModalFocus::new(cx),
            bisect_tested_scroll: ScrollHandle::new(),
            bisect_stop_modal: modal_focus::ModalFocus::new(cx),
            bisect_run_modal: modal_focus::ModalFocus::new(cx),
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
            lfs_consent: None,
            lfs_push_consent: None,
            inspector: SplitLayout::new(SplitSide::Inspector),
            pull_request_detail: SplitLayout::new(SplitSide::PullRequest),
            review_panes: ReviewPanes::default(),
            diff_height: theme::DIFF_DEFAULT_HEIGHT_PX,
            diff_height_saved: theme::DIFF_DEFAULT_HEIGHT_PX,
            sidebar_width_saved: theme::PANE_NAV_DEFAULT_PX,
            inspector_width_saved: theme::PANE_ASIDE_DEFAULT_PX,
            commit_dock: SplitLayout::new(SplitSide::CommitDock),
            commit_dock_saved: SplitLayout::new(SplitSide::CommitDock),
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
            conflict_pause: None,
            conflict_write: None,
            conflicts_may_be_kept: true,
            undo: crate::model::UndoModel::default(),
            fetch_status_read: Default::default(),
            undo_modal: modal_focus::ModalFocus::new(cx),
            local_pull_request_modal: modal_focus::ModalFocus::new(cx),
            new_pull_request: NewPullRequestForm::default(),
            new_pull_request_modal: modal_focus::ModalFocus::new(cx),
            pull_request_after_push: None,
            pull_request_text: PullRequestTextEditor::new(cx),
            pull_request_naming: crate::molecules::DialogFocus::new(cx),
            management: ManagementModel::default(),
            fetch_choices: Default::default(),
            ci: ci::CiView::new(cx),
            insights: InsightsModel::default(),
            insights_subscription: None,
            dependencies: Default::default(),
            dependency_refresh_subscribed: false,
            dependency_policy_focus: FocusRing::default(),
            dependency_scroll: ListState::new(0, ListAlignment::Top, px(theme::LIST_OVERDRAW_PX)),
            dependency_config: None,
            dependency_config_generation: 0,
            dependency_config_focus: cx.focus_handle(),
            dependency_config_focus_pending: false,
            dependency_table_focus: cx.focus_handle(),
            switch_dialog: None,
            switch_dialog_focus: cx.focus_handle(),
            switch_dialog_focus_pending: false,
            history_purge: HistoryPurgeModel::default(),
            history_purge_scroll: ScrollHandle::new(),
            release: ReleaseModel::default(),
            branch_review: BranchReviewModel::default(),
            stack: StackModel::default(),
            pr_stack: crate::model::ReviewStackNav::default(),
            stack_plan: StackPlanModel::default(),
            issues: Revised::default(),
            triage: Revised::default(),
            issues_list_focus: cx.focus_handle().tab_stop(true),
            issues_scroll: ScrollHandle::new(),
            issue_detail_scroll: ScrollHandle::new(),
            issues_activation: None,
            pull_requests_scroll: ScrollHandle::new(),
            pr_suggestions_scroll: ScrollHandle::new(),
            saved_views: Vec::new(),
            settings: RepositorySettingsModel::default(),
            integrations: integrations::IntegrationsState::new(cx),
            agents: None,
            run_titles: HashMap::new(),
            repository_pull_requests: RepositoryPullRequestsModel::default(),
            preview_host,
            outbox: OutboxList::default(),
            local_review: LocalReviewModel::default(),
            pull_requests_focus: cx.focus_handle().tab_stop(true),
            list_keys: PullRequestKeys::default(),
            working_keys: PullRequestKeys::default(),
            management_focus: cx.focus_handle(),
            worktrees_modal: worktrees_modal::WorktreesModalState::new(cx),
            discards_modal: discards_modal::DiscardsModalState::new(cx),
            split: split_changes::SplitDialog::new(cx),
            code_notes: code_notes::CodeNotesState::new(cx),
            local_fit: local_fit::LocalFitState::new(cx),
            issue_branch: None,
            submodule_modal: modal_focus::ModalFocus::new(cx),
            page_focus: DialogFocus::new(cx),
            form_focus: DialogFocus::new(cx),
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
        view.stop_code_index_on_release(cx);
        if !remote {
            view.show_last_status(cx);
        }
        view.load_undo_steps(cx);
        view.load_workers(cx);
        view.load_host(cx);
        view.restore_pane_layout(cx);
        view.restore_sidebar_layout(cx);
        let saved = view.runtime.graph_view(view.path.clone());
        let watching = (!remote && !lore).then(|| {
            (view.runtime.watch_baseline(view.path.clone()), view.runtime.watch(view.path.clone()))
        });
        view._watching = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            open_and_follow(&this, &followed, saved, watching, cx).await;
        });
        view
    }

    fn close_subviews(&mut self) {
        self.issues.close();
        self.triage.close();
        self.stack.close();
        self.close_local_review();
        self.ci.leave();
        self.insights.close();
        self.insights_subscription = None;
    }

    pub fn guard_conflicts_choices(&mut self, cx: &mut Context<Self>) -> bool {
        let dirty = self.operations.conflicts.as_ref().is_some_and(ConflictsModel::has_choices);
        if dirty {
            self.conflicts_leave_resumes = false;
            self.operations.conflicts_leave_confirm = true;
            self.conflicts_leave.open();
            cx.notify();
        }
        !dirty
    }

    fn unsent_work(&self) -> UnsavedWork {
        let mut work = UnsavedWork::of_bar(&self.repository_pull_requests.bar);
        let comment = self.triage.holds_comment().then_some(copy::REVIEW_UNSENT_ISSUE_COMMENT);
        let form = self.repository_pull_requests.local_form.holds_text()
            || self.new_pull_request.holds_text();
        let pull_request = form.then_some(copy::COMMON_NEW_PULL_REQUEST);
        let prompts = self.context.typed_commands().map(|command| {
            if command == ContextCommand::PastePatch {
                copy::REVIEW_UNSENT_PATCH
            } else {
                copy::REVIEW_UNSENT_MESSAGE_REWRITE
            }
        });
        let text =
            self.pull_request_text.holds_text().then_some(copy::REVIEW_UNSENT_PULL_REQUEST_TEXT);
        let creating =
            self.new_pull_request.creating().then_some(copy::REVIEW_UNSENT_CREATING_PULL_REQUEST);
        let typed = comment.into_iter().chain(pull_request).chain(text);
        work.hold(typed.chain(creating).chain(prompts));
        work
    }

    fn discard_form_text(&mut self) {
        self.triage.discard_comments();
        self.repository_pull_requests.local_form.close();
        self.context.discard_typed();
        self.new_pull_request.discard();
        self.pull_request_after_push = None;
        self.pull_request_text.discard();
    }

    pub fn guard_conflicts_before_leaving(
        &mut self,
        given_up: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let clear = given_up || self.guard_conflicts_choices(cx);
        if !clear {
            self.conflicts_leave_resumes = true;
        }
        clear
    }

    pub fn close_given_up_conflicts(&mut self, cx: &mut Context<Self>) {
        self.forget_conflict_choices(cx);
        self.operations.close_conflicts();
    }

    pub fn bar_unsent_text(&self) -> Vec<::texts::Text> {
        self.unsent_work().into_lost()
    }

    pub fn discard_bar_text(&mut self) {
        self.repository_pull_requests.bar.discard_unsent_text();
        self.discard_form_text();
    }

    pub fn guard_unsent_text(&mut self, cx: &mut Context<Self>) -> bool {
        let clear = self.unsent_work().is_empty();
        if !clear {
            self.confirming_discard = true;
            cx.notify();
        }
        clear
    }

    pub fn discard_typed_text(&mut self) {
        if !self.draft_kept {
            self.composer = ComposerModel::default();
        }
        self.commit_suggestion.reset();
        self.issues.discard_comment_drafts();
    }

    pub(super) fn unsent_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.confirming_discard.then(|| {
            unsent_confirmation(
                self.unsent_work().names(),
                Box::new(cx.listener(|view, _: &ClickEvent, _, cx| {
                    view.confirming_discard = false;
                    view.discard_bar_text();
                    cx.emit(RepositoryEvent::Cleared);
                    cx.notify();
                })),
                Box::new(cx.listener(|view, _: &ClickEvent, _, cx| {
                    view.confirming_discard = false;
                    cx.emit(RepositoryEvent::Kept);
                    cx.notify();
                })),
            )
        })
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
        self.open_row_menu = None;
        self.history_deps_mut().set_ref_menu(None);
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

    fn overlay_stack(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.operations.panel_open().then(|| {
            div()
                .debug_selector(|| REPOSITORY_OVERLAY_ID.to_owned())
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .scroll_y(REPOSITORY_OVERLAY_ID)
                .children(self.operation_panels(cx).into_iter().map(fill_overlay))
                .into_any_element()
        })
    }

    fn panel_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(purge) = self.history_purge_panel(cx) {
            return Some(self.page_modal(fill_overlay(purge)));
        }
        if let Some(settings) = self.settings_panel(cx) {
            return Some(self.page_modal(fill_overlay(settings).min_h_0()));
        }
        let panels: Vec<AnyElement> = self
            .release_panel(cx)
            .map(|panel| fill_overlay(panel).into_any_element())
            .into_iter()
            .chain(self.branch_review_panel(cx).map(|panel| fill_overlay(panel).into_any_element()))
            .collect();
        (!panels.is_empty()).then(|| {
            self.page_modal(
                v_flex().flex_1().min_h_0().scroll_y(PANEL_MODAL_SCROLL_ID).children(panels),
            )
        })
    }

    fn page_modal(&self, content: impl IntoElement) -> AnyElement {
        modal(PANEL_MODAL_SELECTOR, &self.page_focus.trap)
            .size(theme::PAGE_MODAL_WIDTH_PX, theme::PAGE_MODAL_HEIGHT_PX)
            .body(div().flex().flex_col().flex_1().min_h_0().child(content))
            .show()
    }

    fn page_open(&self) -> bool {
        self.management.tab().is_some()
            || self.history_purge.is_open()
            || self.release.is_open()
            || self.branch_review.is_open()
            || self.settings.tab().is_some()
    }

    fn follow_modal_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form_open = self.management.dialog_input().is_some()
            || self.management.submodule_form().is_some()
            || self.compare_form.is_open();
        self.form_focus.follow_inside(form_open, window, cx);
        let page_open = self.page_open();
        self.page_focus.follow_inside(page_open, window, cx);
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
        } else if self.open_row_menu.is_some() {
            self.dismiss_row_menu(cx);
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
        } else if self.management.form_open() {
            self.management_action(ManagementAction::CloseForm, cx);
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
        } else if self.history_purge.is_open() {
            self.purge_action(PurgeAction::Close, cx);
        } else if self.settings.tab().is_some() {
            self.settings_action(RepositorySettingsAction::Close, cx);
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
        self.lfs_consent.is_some()
            || self.lfs_push_consent.is_some()
            || self.graph_menu.is_some()
            || self.pill_card.pinned()
            || self.toolbar_menu.is_some()
            || self.management.branch_form_open()
            || self.switcher_menu.is_some()
            || self.open_row_menu.is_some()
            || self.commands.open().is_some()
            || self.management.tab().is_some()
            || self.release.is_open()
            || self.branch_review.is_open()
            || self.history_purge.is_open()
            || self.settings.tab().is_some()
            || self.context.is_open()
            || self.submodule_modal_open()
            || self.management.submodule_form().is_some()
            || self.discards_modal_open()
            || self.split_modal_open()
            || self.local_review.sending().is_some()
            || self.code_notes_open()
            || self.local_fit_open()
            || self.discard_prompt.is_some()
            || self.revision_browser_open()
            || self.rejected_push.pending.is_some()
            || self.operations.dialog.is_some()
            || self.repository_pull_requests.local_form.is_open()
            || self.new_pull_request.shown().is_some()
            || self.pull_request_text.shown()
            || self.bisect.preview.open
            || self.bisect.result_open
            || self.bisect.stop_stage.is_some()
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

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar.toggle();
        cx.notify();
    }

    pub fn kind(&self) -> RepositoryKind {
        if self.lore {
            RepositoryKind::Lore
        } else if self.working.jujutsu() {
            RepositoryKind::Jujutsu
        } else {
            RepositoryKind::Git
        }
    }

    pub(super) fn sidebar_sections(&self, data: &RepositoryData) -> Vec<RefSection> {
        let current = data
            .worktrees
            .listed()
            .and_then(|listing| current_worktree(&self.path, listing))
            .zip(self.working.change_counts())
            .map(|(tree, counts)| (tree.path.as_str(), WorktreeReadout::Counts(counts)));
        let text_query = if contains_revision(&self.filter).is_some() { "" } else { &self.filter };
        let sections = with_run_titles(
            self.branch_contains.restrict(self.base_sections(data, text_query)),
            &self.run_titles,
        );
        let mut arranged = self.sidebar_layout.arrange(with_saved_views(
            with_worktree_overlaps(
                with_worktree_readouts(sections, &self.worktree_counts, current),
                &self.worktree_overlaps,
            ),
            &self.saved_views,
            &self.repository_pull_requests.view_chips(),
            self.repository_pull_requests.open_count(),
            &self.filter,
        ));
        if self.kind().history_only() {
            arranged.retain(|section| section.row_count() > 0);
        }
        arranged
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

    fn toolbar_action(&mut self, action: ToolbarAction, cx: &mut Context<Self>) {
        match action {
            ToolbarAction::Refresh => {
                self.status_request = StatusRequest::Explicit;
                self.branch_protection = None;
                self.reload(cx);
                self.load_attached_tracker_bindings(true, cx);
                self.resolve_picture_origin(cx);
                if self.subview == RepositorySubview::Ci {
                    self.ci_action(CiViewAction::Reload, cx);
                }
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
            self.refuse_management(copy::BRANCH_TARGET_UNAVAILABLE.as_str(), cx);
            return;
        };
        if !self.close_panels(cx) {
            return;
        }
        self.switcher_menu = None;
        self.show_subview(RepositorySubview::History, cx);
        self.reveal_graph_row(row);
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
        self.open_commit_section(cx);
    }

    fn menu_action(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        match action {
            MenuAction::Toggle(menu) => {
                self.switcher_menu = None;
                self.open_row_menu = None;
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

    fn toolbar_actions(&self, space: ToolbarSpace, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let toolbar: ToolbarHandler = bind(&entity, Self::toolbar_action);
        let menu: MenuHandler = bind(&entity, Self::menu_action);
        let command: CommandHandler = bind(&entity, Self::command_action);
        let remote = self.remote_handler(cx);
        let remotes = self.remotes_switcher(space.compact() || !space.command_text(), cx);
        let app: &App = cx;
        repository_toolbar_actions(
            &ToolbarState {
                readiness: ToolbarReadiness {
                    ready: matches!(self.state, RepositoryState::Ready(_)),
                    running: self.commands.running(),
                },
                command_options_ready: self.remote_host.is_some()
                    || self.commands.options().is_some(),
                push_hint: self.commands.push_hint(match &self.state {
                    RepositoryState::Ready(data) => data.current_branch(),
                    _ => None,
                }),
                space,
                remote_host: self.remote_host.clone(),
                open_menu: self.toolbar_menu,
                command_panel: self.commands.open().and_then(|kind| match &self.state {
                    RepositoryState::Ready(data) => Some(CommandPanelState {
                        kind,
                        draft: self.commands.draft(),
                        repository: data,
                        no_verify: self.commands.push_no_verify(),
                        pull_outcome: self.commands.pull_outcome_for(data.current_branch()),
                        shown_push: self.commands.shown_push(&data.remotes, data.current_branch()),
                        push_question: self.commands.push_question(),
                    }),
                    _ => None,
                }),
                shortcuts: app.global::<ShortcutRegistry>(),
                focus: &self.toolbar_focus,
                cx: app,
                kind: self.kind(),
            },
            &ToolbarHandlers { toolbar: &toolbar, command: &command, remote: &remote, menu: &menu },
            remotes,
        )
    }

    pub fn shortcut(&mut self, shortcut: RepositoryShortcut, cx: &mut Context<Self>) {
        let offered = matches!(
            shortcut,
            RepositoryShortcut::FocusSearch
                | RepositoryShortcut::DiffHunk { .. }
                | RepositoryShortcut::Commit
                | RepositoryShortcut::Stage
                | RepositoryShortcut::Unstage
        );
        if !matches!(self.state, RepositoryState::Ready(_))
            || (self.kind().history_only() && !offered)
        {
            return;
        }
        if let Some(reason) = self.kind().refusal_for(shortcut.write_action()) {
            return self.warn(reason.as_str(), None, cx);
        }
        match shortcut {
            RepositoryShortcut::FocusSearch => self.focus_surface_search(cx),
            RepositoryShortcut::ToggleBlame => self.toggle_blame(cx),
            RepositoryShortcut::Run(kind) => self.command_action(CommandAction::Run(kind), cx),
            RepositoryShortcut::Commit => self.commit_shortcut(cx),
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
        if !matches!(self.state, RepositoryState::Ready(_))
            || (self.kind().history_only() && surface != RepositorySurface::Settings)
        {
            return;
        }
        let action = matches!(surface, RepositorySurface::Stack).then_some(WriteAction::Stack);
        if let Some(reason) = self.kind().refusal_for(action) {
            return self.warn(reason.as_str(), None, cx);
        }
        match surface {
            RepositorySurface::PullRequests => {
                self.show_subview(RepositorySubview::PullRequests, cx)
            }
            RepositorySurface::Issues => self.show_subview(RepositorySubview::Issues, cx),
            RepositorySurface::Stack => self.show_subview(RepositorySubview::Stacks, cx),
            RepositorySurface::HistoryPurge => self.purge_action(PurgeAction::Open, cx),
            RepositorySurface::Fit(change) => self.open_local_fit(change, cx),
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
            RepositorySurface::Management(tab) => {
                self.management_action(ManagementAction::Open(tab), cx)
            }
            RepositorySurface::Discards => self.open_discards_modal(cx),
            RepositorySurface::Bisect => self.open_bisect_from_history(cx),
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
                push_note(&self.messages, copy::COMMON_COULD_NOT_OPEN_THE_FILE, Some(detail), cx)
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
        let working_source = self.shown_working_side().is_some_and(WorkingGroup::edits_source)
            && self.pending_file.is_some();
        let editable = (in_revision || working_source) && self.diff.status() == DiffStatus::Ready;
        editable.then(|| Self::view_action(&cx.entity(), Self::open_source))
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
    guarded_overlay(modal_around(panel), focus, cx, on_cancel_key)
}

fn guarded_overlay(
    window: Modal,
    focus: &FocusHandle,
    cx: &mut Context<RepositoryView>,
    on_cancel_key: impl Fn(&mut RepositoryView, &mut Window, &mut Context<RepositoryView>) + 'static,
) -> AnyElement {
    let cancel = cx.listener(move |this, event: &KeyDownEvent, window, cx| {
        if is_destructive_dialog_cancel_key(event.keystroke.key.as_str()) {
            on_cancel_key(this, window, cx);
            cx.stop_propagation();
        }
    });
    window.focus(focus).priority(1).frame(move |frame| frame.on_key_down(cancel)).show()
}

fn confirmation_overlay(
    panel: Div,
    focus: &FocusHandle,
    cx: &mut Context<RepositoryView>,
    on_cancel_key: impl Fn(&mut RepositoryView, &mut Window, &mut Context<RepositoryView>) + 'static,
) -> AnyElement {
    let window = modal_around(panel).frame(|frame| frame.bg(gpui::transparent_black()));
    guarded_overlay(window, focus, cx, on_cancel_key)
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
pub(super) enum DiffSlot {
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
        let column = surface(SurfaceVariant::Island).flex_1();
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
    watching: Option<(RuntimeFuture<String>, RuntimeFuture<HubSubscription>)>,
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
    let unchanged = matches!((&baseline, &current), (Ok(before), Ok(now)) if before == now);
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
    title: ::texts::Text,
    placeholder: ::texts::Text,
    empty: ::texts::Text,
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
            title: copy::COMMON_REMOTES,
            placeholder: copy::REMOTES_SEARCH_PLACEHOLDER,
            empty: copy::NO_REMOTES,
        },
    }
}

fn term_matches(term: &str, values: &[&str]) -> bool {
    values.iter().any(|value| value.to_lowercase().contains(term))
}

impl PullRequestTextHost for RepositoryView {
    fn text_editor(&mut self) -> &mut PullRequestTextEditor {
        &mut self.pull_request_text
    }

    fn text_jobs(&self) -> (Entity<BackgroundJobs>, Entity<MessageCentre>) {
        (self.jobs.clone(), self.messages.clone())
    }

    fn text_saved(&mut self, cx: &mut Context<Self>) {
        self.load_repository_pull_requests(false, cx);
    }
}
