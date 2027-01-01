macro_rules! enum_metadata {
    (
        $(#[$attribute:meta])* $vis:vis enum $name:ident {
            $($(#[$variant_attribute:meta])* $variant:ident $(($binding:ident: $field:ty))? => $values:expr),* $(,)?
        }
        $($method:ident: $result:ty = $index:tt;)*
    ) => {
        $(#[$attribute])*
        $vis enum $name {
            $($(#[$variant_attribute])* $variant $(($field))?),*
        }

        impl $name {
            fn metadata(self) -> ($($result,)*) {
                match self {
                    $(Self::$variant $(($binding))? => $values),*
                }
            }

            $(pub fn $method(self) -> $result {
                self.metadata().$index
            })*
        }
    };
}

pub(crate) use enum_metadata;

mod account_form;
pub mod account_watch;
mod agent_activity;
mod agent_changes;
mod agent_channels;
mod agent_environment;
mod agent_marks;
mod agent_runs;
mod agent_setup;
mod agent_start_question;
mod agent_task_draft;
mod agent_usage;
mod agent_worktrees;
mod ai_help_flow;
mod ai_help_form;
mod automatic_review;
mod bisect;
mod blame;
mod branch_contains;
mod branch_review;
mod change_request_links;
mod check_log;
mod check_log_parse;
mod check_log_steps;
mod ci_insights;
mod ci_runs;
mod coalesced_read;
mod code_notes;
mod code_search;
mod command_palette;
mod comment_body;
mod commit_card;
mod commit_identity;
mod commit_selection;
mod commit_suggestion;
mod companion;
mod compare_files;
mod compare_form;
mod composer;
mod conflicts;
mod consequence;
mod constellation;
mod context_menu;
mod conversation;
mod coupling;
mod dependency_compare;
mod dependency_config;
mod dependency_explore;
mod dependency_facets;
mod dependency_insights;
mod dependency_policy_form;
mod dependency_tokens;
mod detail;
mod diff;
mod diff_context;
mod diff_pane;
mod diff_range;
mod diff_sources;
mod diff_syntax;
mod diff_threads;
mod discard;
mod edge_router;
mod engine;
mod excalidraw;
mod explain;
mod feedback;
mod file_tree;
mod find;
mod fit_ask;
mod fit_rows;
mod flow_canvas;
mod flow_edits;
mod flow_library;
mod flow_panes;
mod flow_runs;
mod flow_simulation;
mod flow_workspace;
mod footer;
mod forge_clone;
mod form_focus;
mod graph;
mod graph_columns;
mod graph_heat;
mod graph_hover;
mod graph_insights;
mod graph_refs;
mod graph_worktrees;
mod history_purge;
mod history_reorder;
mod insights;
mod insights_axis;
mod inspection;
mod inspector;
mod issue_pill;
mod issue_ranges;
mod issues;
mod lane_geometry;
mod layer_form;
mod load_gate;
mod local_checks;
mod local_pull_request_form;
mod local_pull_requests;
mod local_review;
mod managed;
mod management;
mod menu_highlight;
mod mermaid_class;
mod mermaid_flowchart;
mod mermaid_gantt;
mod mermaid_groups;
mod mermaid_pie;
mod mermaid_sequence;
mod mermaid_state;
mod mermaid_style;
mod message_rows;
mod model_form;
mod multiplan;
mod multiplan_approval;
mod multiplan_edit;
mod multiplan_panel;
mod multiplan_scene;
mod new_pull_request_form;
mod node_canvas;
mod operations;
mod outbox_conflicts;
mod ownership_gaps;
mod palette_match;
mod palette_results;
mod person_picture;
mod pr_commits;
mod pr_list_query;
mod pr_qualifiers;
mod pr_query_expr;
mod pr_saved_views;
mod presence;
mod preview_comparison;
mod preview_components;
mod preview_places;
mod preview_runtime;
mod preview_setup;
mod project_picker;
mod provider_card;
mod provider_review;
mod pull_request_actions;
mod pull_request_defer;
mod pull_request_keys;
mod pull_request_preview;
mod pull_request_text_form;
mod pull_requests;
mod queue;
mod quit_agreement;
mod rebase;
mod recency_cache;
mod ref_folders;
mod release;
mod release_start;
mod remote_host;
mod remote_workers;
mod repository;
mod repository_commands;
mod repository_pull_requests;
mod repository_rules;
mod repository_settings;
mod review_actions;
mod review_drafts;
mod review_insight;
mod review_marks;
mod review_panes;
mod review_runs;
mod reviewer_suggestions;
mod revised;
mod revision_browser;
mod rows;
mod run_account;
mod saved_pull_requests;
mod secret_save;
mod selection_check;
mod settings;
mod shell_chrome;
mod shell_entries;
mod sidebar_focus;
mod sidebar_layout;
mod sign_in_prompt;
mod sound;
mod sound_deck;
mod source_dialog;
mod source_edit;
mod spaces;
mod split_changes;
mod stack;
mod stack_lanes;
mod stack_operation;
mod stack_plan;
mod stash_preview;
mod submodule_history;
mod switch_dialog;
mod tab_drag;
mod tab_model;
mod terminal_colors;
mod terminal_tabs;
mod text_flow;
mod text_tables;
mod thread_anchor;
mod thread_ui;
pub mod times;
mod tooltip;
pub mod triage;
mod undo;
mod unsaved_work;
mod working_tree;
mod worktree_health;
mod worktree_modal;
mod worktree_overlap;

use std::collections::BTreeMap;
use std::fmt::Display;

use crate::copy;
use chrono::TimeZone;
use workspace_runtime::dashboard::{DashboardFailure, DashboardSnapshot};
use workspace_runtime::dashboard_filter::{EmptyReason, RecentFilter, select_recents};

pub use account_form::{
    ACCOUNT_TABS, AccountAction, AccountField, AccountForm, AccountMenu, AccountRequest,
    AccountTab, DEPLOYMENTS, IntegrationKind, SCOPES, SIGN_IN_KINDS, SignInAvailability,
    TOKEN_KINDS, TrackerRequest, account_tab_text, deployment_text, scope_text, sign_in_descriptor,
    sign_in_failure_detail, sign_in_finished, sign_in_line, token_kind_text,
};
pub use agent_activity::{ActivityKind, ActivityRow, AgentWork, activity_rows, bus_sender};
pub use agent_changes::{
    ChangesTarget, changed_file_entry, changes_target, changes_unavailable_label,
};
pub use agent_channels::{
    APPROVAL_SCOPES, AgentChannelsModel, BusList, ChannelAction, ConversationThread, ExtraBusPages,
    MAILBOX_MODES, RunBusSnapshot, RunToolingSnapshot,
};
pub use agent_environment::{
    AgentEnvironmentModel, EnvironmentAction, RunEnvironment, approval_rows, refused_commit,
};
pub use agent_marks::{AgentMarkView, AgentMarks, MarkLoad, MarkPlan};
pub use agent_runs::{
    AgentRunAction, AgentRunsModel, AgentWindow, AgentsMode, AgentsScope, ChoiceLoad, ConsoleTab,
    ControlRequest, LineBuffer, LogContent, ReplayOutcome, RunAnswer, RunControl, RunGroup, RunRow,
    Selection, artifact_name, cli_exit_reason, output_note, publish_notice, review_answers,
    run_controls, run_kind_label, run_state_label, run_state_tone, run_title, stoppable,
    tool_call_deadline,
};
pub use agent_setup::{AgentSetupAction, AgentSetupModel, SetupKey, SetupStep, SetupStepState};
pub use agent_start_question::{
    AccountPreferenceQuestion, AgentStartQuestion, AgentStartQuestionModel, PendingAgentStart,
    StartAnswer, account_preference_body, needs_agent_choice,
};
pub use agent_task_draft::{
    AgentTaskDraft, BranchSlot, FlowPick, IssueTicket, REVIEW_TARGET_KINDS, ReviewTargetKind,
    ReviewTargetOption, TASK_FIELD_COUNT, TASK_KINDS, TaskBase, TaskDrafts, TaskField, TaskKind,
    TaskKindOption, TaskSubmission,
};
pub use agent_usage::{
    KIND_HEADERS, StatsRow, UsageDay, UsageView, pool_account, throughput_window_start_ms,
    usage_view,
};
pub use agent_worktrees::{OwnedWorktree, Worktrees};
pub use ai_help_flow::{AskFlow, AskPhase, AskRun, AskStep, ConsentAnswer, decide_step};
pub use ai_help_form::{
    AiHelpAccountState, AiHelpAction, AiHelpDiscovery, AiHelpForm, AiHelpFormField,
    AiHelpFormRefusal, AiHelpLoad, AiHelpServiceChoice,
};
pub use automatic_review::{
    LoadedReview, NoteAction, NoteGroups, NoticeScope, ReviewFeed, ReviewNotice,
    ReviewSettingsAction, ReviewSettingsForm, ReviewSettingsLoad, ReviewSettingsSave,
    ReviewSettingsScope, SharedReviewFeed, announce_review_change, note_groups, note_markers,
    note_status, review_cost_line, review_notice,
};
pub use bisect::{
    BisectBarAction, BisectBarView, BisectCommitRef, BisectMarkKind, BisectMarks, BisectModel,
    BisectPossibleRange, BisectPreviewAction, BisectPreviewForm, BisectResultAction,
    BisectResultView, BisectRunAction, BisectRunLocation, BisectRunModel, BisectRunProgressView,
    BisectRunStage, BisectStopStage, CommitPullRequestsOutcome, PossibleBisectQuery, bisect_bar,
    bisect_marks, bisect_result, bisect_verdict_label, own_bisect_worktree_paths, primary_bisect,
};
pub use blame::{BlameCommit, BlameLine, BlameModel};
pub use branch_contains::{BRANCH_CONTAINS_DEBOUNCE, ContainsFilter, contains_revision};
pub use branch_review::{
    BranchReviewAction, BranchReviewField, BranchReviewModel, BranchReviewRefusal,
    BranchReviewWrite,
};
pub use change_request_links::link_references;
pub use check_log::{
    CheckDetail, CheckLog, CheckLogPhase, CheckLogRow, GROUP_CLOSED_MARK, GROUP_OPEN_MARK,
    GROUP_SUFFIX_SEPARATOR, GroupHeader, LogFold, LogOutlineEntry, LogSubject, wrapping_step,
};
pub use check_log_parse::{
    CheckLogGroup, CheckLogLine, CheckLogLineKind, CheckLogSpan, CheckLogTone, ParsedCheckLog,
};
pub use check_log_steps::assign_log_steps;
pub use ci_insights::{
    CiCard, CiCheckRow, CiInsightsBody, CiRunPoint, CiSlowRow, ci_job_outcome, ci_percent,
    ci_seconds, ci_unavailable_line,
};
pub use ci_runs::{
    CiConfirm, CiDialog, CiFilterDraft, CiListPhase, CiRunsModel, CiSelection, CiStartForm,
    CiViewAction, job_scene,
};
pub use coalesced_read::CoalescedRead;
pub use code_notes::{
    CodeNoteChange, CodeNotesAction, CodeNotesModel, NoteComposer, NoteConfirmation, NoteLine,
    NoteTarget, NotesDialog,
};
pub use code_search::{
    CodeFileMatch, CodeSearchEffect, CodeSearchModel, CodeSearchStatus, FindScope, commit_range,
    log_filter,
};
pub use command_palette::{
    CommandPalette, FileListing, PALETTE_RESULT_LIMIT, PaletteAction, PaletteEntry, PaletteNeed,
    PaletteRepository, PaletteScope, PaletteSources, PaletteTarget, palette_entries,
};
pub use comment_body::{BodySegment, anchor_segments, body_segments, suggestion_block};
pub use commit_card::{
    CardKey, CardMove, CardTimer, CommitCard, CommitCardView, cursor_target, near_end, reveal_span,
};
pub use commit_selection::{CommitSelection, PickCommit, Picks, RangeKey, SelectionGesture};
pub use commit_suggestion::{
    CommitSuggestionAvailability, CommitSuggestionModel, CommitSuggestionOutcome,
    commit_suggestion_availability,
};
pub use companion::{
    CompanionReadout, CompanionRowKind, companion_action_line, companion_history,
    companion_row_kind, companion_rows,
};
pub use compare_files::{CompareBasis, CompareFiles, RangeSummary};
pub use compare_form::{CompareField, CompareForm};
pub use composer::{
    AmendState, CommitDrafts, CommitMoment, ComposerAction, ComposerField, ComposerModel,
    ComposerRefusal, ComposerSnapshot, DockTab, SUMMARY_LIMIT, commit_prefix, message_notices,
};
pub use conflicts::{
    ConflictCase, ConflictFile, ConflictScope, ConflictSide, ConflictsModel, HunkChoice, HunkPick,
    HunkState, LineSelection, PaneLine, PaneText, ResultEditor,
};
pub use consequence::{ConsequenceRead, ConsequenceView, RemoteRewriteNote, StashDropPrompt};
pub use constellation::{
    AnalysisState, CARD_GUTTERS, CardHunk, CardNote, CardRows, CardThread, Constellation,
    ConstellationSession, DetailLevel, FRAME_HEADER_PX, FoldView, NEAR_DIFF_LINES, NodeProgress,
    ReviewMode, diff_text,
};
pub use context_menu::{
    BranchContext, BranchWorktree, ContextAction, ContextCommand, ContextEffect, ContextItem,
    ContextMenu, ContextTarget, FolderDeletion, Inspection, Picker, PrimaryRef, RefView,
    TagSigning, TipCommit, apply_patch_plan, effect, items, items_in, submit,
};
pub use conversation::{ConversationComment, conversation_comments};
pub use coupling::{Notice, coupling_notices};
pub use dependency_compare::{
    DeltaKind, DependencyCompareSummary, DependencyDeltaDetailView, DependencyDeltaRowView,
    DependencyRefsView, RefSide,
};
pub use dependency_config::{
    DependencyConfigDialog, config_note_copy, config_tool_label, config_tool_version,
};
pub use dependency_explore::{
    BumpDiffLine, BumpPlanView, ExploreData, ExploreKind, ExploreView, FixView, LocationKind,
    NodeState, TreeRowView, UsageGroupView, UsageRowView, UsagesView,
};
pub use dependency_facets::{
    CHIP_FACETS, DependencyPolicyView, FacetGroup, FacetGroupView, FacetRowView, FacetValue,
    NeedGroup, PackageId, PolicyExpiry, RelationFacet, StatusFacet,
};
pub use dependency_insights::{
    CooldownField, DependencyAction, DependencyColumn, DependencyCompareLoad,
    DependencyCompareOutcome, DependencyDetailLoad, DependencyDetailRowView, DependencyDetailView,
    DependencyFindingView, DependencyGroupView, DependencyInsightsModel, DependencyInventoryBody,
    DependencyInventoryLoad, DependencyInventoryRowView, DependencyInventoryView,
    DependencyLineView, DependencyLoad, DependencyOriginView, DependencyRowView,
    DependencySelection, DependencySettled, DependencySort, DependencyStatus, DependencyStep,
    RiskGroup, SeverityBand, StatusNote, TokenReleaseLoad, ecosystem_tag, ecosystem_tone,
    failure_report, licence_reason, read_notices, severity_style, summary_rows,
};
pub use dependency_policy_form::{
    AdvisoryCardView, ChangelogLineView, POLICY_DURATIONS, POLICY_KINDS, POLICY_SCOPES,
    PackageFactsView, PolicyCardView, PolicyField, PolicyFormView, TimelineEntryView,
    VersionRowView,
};
pub use dependency_tokens::{
    AdvisoryVerdict, CardMisfit, DependencyCardView, LineToken, TokenPointer,
};
pub use detail::{
    CommitHeader, DetailEffect, DetailModel, DetailStatus, FileEntry, FileStats, LineCounts,
    StatCells, StatsTruncation, StatusCode, Unavailable, initials, with_trailer_breaks,
};
pub use diff::{
    Anchoring, BinaryNotice, CommentTarget, ContextLoad, DiffEffect, DiffLayout, DiffLineView,
    DiffMode, DiffModel, DiffRead, DiffRow, DiffStatus, DiscardTarget, FileHeader, FileLocation,
    FilePaths, GapRow, ImageDimensions, ImageNotice, ImagePreview, LfsDownloadTarget, LineAnchor,
    LoadedImage, LoadedUasset, Media, PictureId, ReadyImage, TokenCache, UassetPreview,
    UassetReady, diff_read, flatten, image_change_line, image_lfs_target, image_preview,
    is_uasset_path, lfs_download_too_large, media_row_key, sound_lfs_target, uasset_lfs_target,
    uasset_notice_line, uasset_preview,
};
pub use diff_context::{ContextDirection, ContextGap, ContextIntent, initial_gaps};
pub use diff_pane::DiffPane;
pub use diff_range::{LineRange, RangeGesture, RangeSource};
pub use diff_sources::{ParsedSources, ReviewRevisions, SourceOrigin, SourceRequest};
pub use diff_syntax::{
    CAPTURE_KINDS, EMBEDDED_CAPTURE, Emphasis, SourceSyntax, SyntaxFailure, SyntaxKind,
    SyntaxLanguage, TextRun, changed_word_ranges, recolor_sourced, record_syntax_failure,
    sourced_emphases, syntax_emphases, syntax_language, take_syntax_failures, text_emphases,
    text_runs, word_emphasis,
};
pub use diff_threads::{ThreadBlock, ThreadColumn, card_thread_block};
pub use discard::{
    DiscardMutationSummary, DiscardRetry, DiscardRow, DiscardSaveRequired, DiscardsModalAction,
    DiscardsModalModel, DiscardsStatus, discard_capture, discard_rows, discard_summary,
    save_required_mutation, save_required_plan,
};
pub use edge_router::{CORNER_RADIUS_PX, EdgeLabels, arrow_bounds, place_labels, rounded_polyline};
pub use engine::{consent_rows, fetch_outcome_rows, push_outcome_rows, repository_engine_rows};
pub use excalidraw::{Drawing, DrawingError, drawing_preview, excalidraw_drawing};
pub use explain::{ExplainModel, ExplainOutcome, ExplainPhase, ExplainTarget, explain_span_sha};
pub use feedback::{AttachedImage, FeedbackAction, FeedbackField, FeedbackForm, FeedbackPending};
pub use file_tree::DetailRow;
pub use find::{FindState, next_hit};
pub use fit_ask::FitAsk;
pub use fit_rows::FitRow;
pub use flow_canvas::{
    DragOutcome, FlowCanvasSession, FlowPort, flow_card_height, flow_ports, flow_scene,
};
pub use flow_edits::{
    FlowStepper, ReleaseField, StepperState, flow_step_name, stepper_state, wired_to,
};
pub use flow_library::{
    CanvasView, FlowAction, FlowField, FlowLibraryModel, FlowListing, FlowWindow, VersionRequest,
    is_included_flow,
};
pub use flow_panes::FlowPanes;
pub use flow_runs::{
    DecisionGate, DecisionRequest, ExecutionRow, FlowDecision, FlowRunsModel, FlowTab, RunEvent,
    RunFilter, RunStepRow, allowed_flow_decisions, execution_run_links, execution_state_label,
    execution_tone, failure_reason, gate_reasons, is_failure, lacks_checks, node_state_label,
    node_state_tone, run_duration_label, run_events, run_position, run_started_label,
    run_step_rows, run_verdict,
};
pub use flow_simulation::{FlowSimulationModel, OutcomeChoice};
pub use flow_workspace::{
    RepositoryChoice, RunField, StepCard, flow_package, step_cards, step_summary,
};
pub use footer::{FetchHistory, FooterBranch, FooterHead};
pub use forge_clone::{FirstRun, ForgeAction, ForgeBrowser, ForgeListing, WizardStep};
pub use graph::{
    CommitRowView, GraphModel, GraphRow, GraphRowKey, GraphStatus, PageEffect, PageRequest,
    row_scroll_offset_px,
};
pub use graph_columns::{GraphColumn, GraphColumns, rail_width};
pub use graph_heat::{GRAPH_HEAT_CHOICES, GRAPH_HEAT_REQUEST_DELAY, GraphHeat, HeatRequest};
pub use graph_hover::{GraphHover, HoverTrack};
pub use graph_insights::{
    BinRange, GRAPH_INSIGHTS_BAR_MIN_FRACTION, GraphInsights, bar_fraction, bin_bounds,
};
pub use graph_refs::{
    BranchCardView, GraphRefAction, GraphRefView, RefTone, RefTracking, short_ref_label,
};
pub use graph_worktrees::{
    WorktreeDescription, WorktreeReadout, WorktreeRowView, current_worktree, describe_worktree,
    middle_ellipsis, worktree_rows, worktree_status_targets, worktree_tooltip,
};
pub use history_purge::{
    HistoryPurgeModel, PurgeAction, PurgeField, PurgeRefusal, PurgeStep, PurgeTarget, SizeAudit,
    literal_path, purge_job_id, repository_name,
};
pub use history_reorder::{
    CommitDrag, HistoryFingerprint, HistoryReorder, ReorderGate, ReorderOutcome, ReorderReason,
    drag_line, reorder_block,
};
pub use insights::{
    BarCell, CALENDAR_CELLS, CalendarCell, CommitLine, GROUPINGS, InsightsAction, InsightsBody,
    InsightsModel, InsightsPick, InsightsPreset, InsightsReady, PUNCH_HOURS, PeriodDependencies,
    PunchCell, StatTile, StatTone, day_label, epoch_day, group_thousands, grouping_label,
    grouping_slug, heat_level, parse_day, period_through, weekday_row,
};
pub use insights_axis::{Axis, AxisTick, SPARK_BUCKETS, axis_fraction, nice_axis, sparkline};
pub use inspection::{
    Before, InspectionEffect, InspectionModel, InspectionRequest, InspectionRow, InspectionStatus,
};
pub use inspector::{SplitDrag, SplitLayout, SplitSide};
pub use issue_pill::IssuePill;
pub use issue_ranges::{
    GITVANE_ISSUE_LINK_SCHEME, LinkedIssueKeys, comment_issue_ranges, issue_ranges,
    linkify_issue_references,
};
pub use issues::{
    CommentOrder, IssueEntry, IssueFilter, IssueOrigin, IssueRow, IssueSort, IssueStateFilter,
    IssueTarget, IssueView, IssuesAction, IssuesBody, IssuesModel, assignee_label, failure_detail,
    failure_line, full_description, hover_key, is_parent_for_relation, is_subtask_of_relation,
    parent_key, source_name,
};
pub use lane_geometry::{
    Dimming, DisplayRail, NodeShape, Span, Vertex, bezier, edge_dash, edge_points, lane_color,
    lane_x, level_y, node_shape, overflows, pass_through, spans,
};
pub use layer_form::{LayerAction, LayerField, LayerForm, LayerSource};
pub use load_gate::Begin;
pub use local_checks::{ChecksAction, ChecksField, ChecksForm, DEFAULT_CHECK_MINUTES, check_line};
pub use local_pull_request_form::{
    LocalPullRequestDraft, LocalPullRequestField, LocalPullRequestForm,
};
pub use local_pull_requests::{LocalPullRequestGroup, local_pull_request_count};
pub use local_review::{
    AgentReviewDigest, AgentSuggestionRow, CheckRowView, CheckSeverity, LocalReviewAction,
    LocalReviewField, LocalReviewMeta, LocalReviewModel, LocalReviewSnapshot, LocalReviewTab,
    LocalReviewView, MergeChoice, PendingSend, ThreadCommentView, ThreadView,
};
pub use managed::{
    CardMark, CliGate, DeliveryState, EngineOutcome, GUEST_IMAGE_LICENCES_URL, ManagedAction,
    ManagedCommand, ManagedDetail, ManagedPage, ManagedRow, ManagedState, ModelBusy, ModelLogin,
    about_rows, agent_status_loading_rows, agent_status_rows, cli_gate, delivery_rows,
    git_account_rows, guest_layer_rows, has_trackers, layer_rows, model_provider_rows,
    note_token_expiry, snapshot_usage_rows, token_expiry_warning, tracker_rows,
};
pub use management::{
    ConsequenceRequest, DEFAULT_STALE_AFTER_DAYS, DraftEdit, HealthTableRow, InspectorField,
    ManagementAction, ManagementBatch, ManagementBody, ManagementConfirmation, ManagementInput,
    ManagementModel, ManagementPlan, ManagementRefusal, ManagementRow, ManagementTab,
    PRIMARY_FIELD, RequestPlan, SubmoduleForm, SubmoduleInspectorView, SubmoduleSubmission,
    SubtreeDraft, SubtreeFetchPlan, SubtreeMode, SubtreePushPlan, SubtreeSubmission,
    TeamDocumentNamePlan, TeamDocumentSyncPlan, branch_busy_blocker, remove_worktree_plan,
    stash_label, stash_plan, worktree_unavailable_line,
};
pub use menu_highlight::{HighlightStep, MenuHighlight};
pub use mermaid_class::parse_class_diagram;
pub use mermaid_flowchart::{
    DiagramShape, Flowchart, FlowchartLayout, MermaidError, PlacedEdge, PlacedNode,
};
pub use mermaid_gantt::gantt_layout;
pub use mermaid_pie::pie_layout;
pub use mermaid_sequence::{DiagramLayout, SequenceDiagram, label_size};
pub use mermaid_state::parse_state_diagram;
pub use mermaid_style::NodeStyle;
pub use message_rows::{MessageRow, group_messages, unread_rows};
pub use model_form::{
    KeyText, ModelField, ModelForm, ModelFormAction, ModelFormRefusal, ModelLane,
};
pub use multiplan::{
    GraphKey, GraphMove, MultiplanAction, MultiplanAnalysisView, MultiplanChoice,
    MultiplanGraphNodeView, MultiplanGraphView, MultiplanLoad, MultiplanPopover, MultiplanQueue,
    MultiplanQueueGroup, MultiplanQueueRow, MultiplanRepositoryLabel, MultiplanTab, ShownAnalysis,
    WindowField, available_stacks,
};
pub use multiplan_approval::{
    MultiplanApprovalView, MultiplanBuildTarget, MultiplanDecisionLine, MultiplanSummaryView,
    ensure_build_started, ensure_pull_request_created,
};
pub use multiplan_edit::{
    EditRequest, PlanAction, PlanCardView, PlanChoice, PlanField, PlanInput, PlanMenu, PlanOpen,
    RepositoryPick, unorder,
};
pub use multiplan_panel::{
    AskAction, AskDraft, AskField, MultiplanCheckView, MultiplanDetailState, MultiplanOptionView,
    MultiplanPanelInput, MultiplanPanelView, MultiplanQuestionView, MultiplanRepositoryNotice,
    QuestionAction, RepositoryAction,
};
pub use multiplan_scene::{MultiplanLens, MultiplanScene, MultiplanSceneCard};
pub use new_pull_request_form::{NewPullRequestAction, NewPullRequestForm};
pub use node_canvas::{
    Anchor, CULL_MARGIN_PX, CanvasBounds, CardEdge, FIT_PADDING_PX, HALF, MINIMAP_MARGIN_PX,
    MINIMAP_MIN_MARK_PX, MINIMAP_WIDTH_PX, Minimap, PanZoom, Point2, Rect, Scene, SceneEdge,
    SceneFrame, UNIT_SCALE, Viewport, ZOOM_STEP_FACTOR, canvas_centre, dashed, hit_test,
    minimap_frame, minimap_shown, route_bounds, step_target, visible_indices,
};
pub use project_picker::{ProjectPicker, ProjectPickerAction};
pub use pull_request_text_form::{PullRequestTextAction, PullRequestTextForm, TextTarget};
pub use quit_agreement::QuitAgreement;
pub use release_start::{
    ReleaseAsk, ReleaseStartAction, ReleaseStartModel, ReleaseStepRow, ReleaseStop,
    ReleaseStopRequest, ReleaseSubject, release_conflict, release_done_lines,
};
pub use text_tables::{
    TableLine, TableRequest, TableSheet, TableState, TableSwitch, TextTables, changed_text,
    safe_row_text, table_cell_text, table_width_px,
};
pub use undo::{UndoConfirmation, UndoModel, undo_request};

pub use gitvane_core::stack_plan::PlanSeed;
pub use operations::{
    INTEGRATION_COMMIT_PAGE_SIZE, IntegrationDialog, IntegrationOption, MovedCommitsPage,
    OperationAction, OperationContext, OperationOutcome, OperationPlan, OperationRefusal,
    OperationsModel, RebaseTyped, RecoveryRow, SessionRow, block_line, classify_results,
    ends_conflicts, finish_plan, integration_commits_line, integration_label, integration_leftover,
    integration_slug, merge_local_changes, recovery_plan, recovery_rows, session_abort_plan,
    session_from_outcome, session_rows, submit_plan,
};
pub use outbox_conflicts::{OutboxConflictView, OutboxIntent, OutboxKey, OutboxList, review_waits};
pub use ownership_gaps::{
    OwnershipEffect, OwnershipGapsModel, OwnershipInputs, OwnershipLine, OwnershipRows,
    ownership_window_start,
};
pub use palette_match::{Needle, PaletteMatch};
use palette_results::Ranked;
pub use palette_results::{CommitRanking, FileRanking};
pub use pr_commits::{CommitOpening, CommitRefusal, CommitRequest, PrCommits, ShownCommit};
pub use pr_list_query::{
    Adornment, CiBucket, FacetKey, FacetOption, FacetRefusal, HintProblem, MAX_QUERY_TERMS,
    PrFacet, PrListQuery, PrListSort, QueryHint, QueryTerm, ReviewBucket, RowFacts, Suggestion,
    TermKey, TokenFix, Validity, open_only_query, suggestions,
};
pub use pr_qualifiers::qualifier_names;
pub use pr_saved_views::{AccountViews, ViewChipView, ViewScope};
pub use presence::{CanvasPresence, PresenceChange, PresenceMark};
pub use preview_comparison::{ComparisonAction, ComparisonView, PreviewComparison};
pub use preview_components::{PreviewComponents, PreviewFile, PreviewFileView, PreviewStep};
pub use preview_places::{
    PreviewPlaces, PreviewViewport, halts_preview_page, reopens_preview_page, storable_route,
};
pub use preview_runtime::PreviewRuntimeState;
pub use preview_setup::{PreviewSetupAction, PreviewSetupForm, PreviewSetupMenu};
pub use provider_card::{
    CardTarget, CardValue, CardView, PillCardBody, ProviderReference, colour_code,
};
pub use provider_review::{
    CheckDuration, CheckRun, GroupFile, IssueMenuEntry, ProviderReviewModel, ReviewAvailability,
    ReviewCheck, ReviewCheckState, ReviewHeader, ReviewKey, ReviewLookup, ReviewRow, ReviewSideTab,
    ReviewTarget, ReviewThread, ReviewThreadComment, ReviewThreadState, ReviewThreadsStatus,
    StatusEffect, files_failure_reportable, patch_download_name, prepare_files, read_files,
    split_status_diagnostics,
};
pub use pull_request_actions::{
    CommentDraftKey, MERGE_METHODS, PendingWrite, PostedComment, PullRequestBarEffect,
    PullRequestBarState, PullRequestBarView, PullRequestCheckoutTarget, PullRequestCommand,
    PullRequestCommandOutcome, PullRequestControl, ReviewCommand, ReviewerSearchOutcome,
    comment_block, control_block, labels_after_add, labels_after_remove, merge_button_label,
    merge_method_label, verdict_control_block,
};
pub use pull_request_defer::{
    DEFAULT_DEFER_MINUTES, DEFER_PRESET_MINUTES, DeferAction, DeferPrompt, Deferrals, unix_millis,
};
pub use pull_request_keys::{EscapeStep, PullRequestKey, PullRequestKeys, escape_step};
pub use pull_request_preview::{
    PreviewAction, PreviewField, PreviewForm, PreviewInputs, PreviewModel, PreviewPanelView,
    PreviewSide, PreviewTarget, preview_edit_result, preview_export_result, preview_inputs,
    preview_pair_refusal, preview_rejection_line,
};
pub use pull_requests::{
    CiCounts, LabelView, MergeShortcutKind, OfflineMark, OfflineMarks, PillView,
    PullRequestBarAction, PullRequestCardState, PullRequestCardView, PullRequestGroupView,
    PullRequestHead, PullRequestNotice, PullRequestRowDetail, PullRequestRowView,
    RepositoryOfflineMarks, ReviewSummary, ReviewerView, RowChange, RowCi, StackKey, StackLeads,
    ViewerSignals, ci_status_kind, collapse_stacks, filter_label, has_failure_before, is_browsable,
    notice_text, open_offline_synced_at, provider_failure_detail, pull_request_notices,
    row_has_outbox, row_offline_texts, row_review_pending, stack_lead_of, state_pill,
    sync_failure_detail, sync_failure_reason, updated_ago,
};
pub use queue::{
    PullRequestSummaryState, QueueGroup, QueueItem, QueueKind, QueueTarget, SourceState,
    agent_items, check_items, has_review_targets, plan_items, review_item, review_targets,
};
pub use rebase::{
    BoundsField, PageMove, REBASE_ACTIONS, RebaseDraft, RebaseDrag, RebasePreviewRow, RebaseRow,
    StepMove, action_label, short_oid,
};
pub use ref_folders::{RefEntry, RefFolder, fold_rows, folder_scope, group_entries, names_folder};
pub use release::{RELEASE_MINIMUM_TAGS, ReleaseAction, ReleaseEnd, ReleaseModel, ReleaseRefusal};
pub use remote_host::{RemoteHostState, RemoteHostView, remote_host_section};
pub use remote_workers::{
    MAX_EARLY_LEASES, MAX_LOG_BYTES, MAX_LOG_RECORDS, MAX_RUNS, RemoteWorkersModel, SessionKey,
    WorkerLog, WorkerRefusal, WorkerRun, outcome_label,
};
pub use repository::{
    BranchDrag, DivergenceKey, DropPlan, HeadChip, Listing, LoadEffect, LoadGate, OperationKind,
    RefGroup, RefRowKind, RefRowView, RefSection, RefSectionKind, RepositoryData, RepositoryKind,
    RepositorySubview, RepositorySurface, RepositorySurfaces, SectionStates, StashDropStep,
    StashRowAction, StickySection, WatchStartEffect, WriteAction, local_branch_row_id,
    mutation_unavailable_reason, names_remote, remote_branch_row_id, remote_name_row_id,
    saved_view_id, sidebar_sections, stash_index, sticky_section, unavailable_line,
    unavailable_reason, watch_start_effect, with_run_titles, with_saved_views,
    with_worktree_overlaps, with_worktree_readouts,
};
pub use repository::{OfferedOperations, STOPPED_ACTIONS, is_offered};
pub use repository::{TAG_REF_PREFIX, TrackerIndex, tracker_index};
pub use repository_commands::{
    CommandAction, CommandKind, CommandPlan, CommandRefusal, CommandReport, CommandsModel,
    MenuAction, MenuChoice, MenuItem, PULL_POLICIES, PushName, PushQuestion, RepositoryShortcut,
    SwitcherMenu, ToolbarAction, ToolbarMenu, ToolbarReadiness, ToolbarSpace, command_unavailable,
    default_remote_name, lost_unlisted, policy_hint, policy_label, push_warning_lines,
};
pub use repository_pull_requests::{
    DeploymentLookup, FreshnessView, LinkedView, LocalRowView, NO_COUNTS, OpenPullRequest,
    PrDensity, PullRequestFilter, PullRequestStateFilter, RepositoryPullRequestsAction,
    RepositoryPullRequestsBody, RepositoryPullRequestsModel, SEARCH_WALK_MAX_PAGES, StateCounts,
    SyncIndicator, SyncOutcome, local_listing_error, not_linked_line, replay_held, sync_outcome,
    unsent_review,
};
pub use repository_rules::{
    Removal, RepositoryRulesModel, RuleEditor, RulesAction, ServerEditor, ServerField,
};
pub use repository_settings::{
    AgentAccessSettingsBody, DetectedTrackerBindings, OpenFolder, PendingChange,
    RepositoryAccessBody, RepositoryGrantRow, RepositoryHead, RepositorySettingsAction,
    RepositorySettingsBody, RepositorySettingsContext, RepositorySettingsModel,
    RepositorySettingsRow, RepositorySettingsTab, RevokeRefusal,
};
pub(crate) use review_actions::refused;
pub use review_actions::{ReviewForm, ReviewVerdict, body_block, verdict_block};
pub use review_drafts::{
    ComposerSurface, DraftBinding, DraftCommentEdit, DraftComposer, DraftPhase, DraftRecovery,
    DraftRecoveryAction, DraftRecoveryRequest, DraftSave, DraftSnapshot, DraftSubmit,
    PendingControls, PendingRow, ReviewDrafts, SubmitRoute, snapshot_route,
};
pub use review_insight::{
    ReviewGroupRow, ReviewGroups, ReviewIntent, ReviewStack, ReviewStackLayer, ReviewStackNav,
};
pub use review_marks::{MarkChange, ReviewMarks, ReviewMarksSnapshot, node_file};
pub use review_panes::ReviewPanes;
pub use review_runs::{ReviewRunEntry, ReviewRuns, ReviewRunsIntent};
pub use reviewer_suggestions::{
    REVIEWER_QUERY_MIN_CHARS, ReviewerPool, ReviewerSuggestion, accepted_reviewer,
    rank_reviewer_suggestions,
};
pub use revised::Revised;
pub use revision_browser::{BrowserRow, FileState, RevisionBrowserAction, RevisionBrowserModel};
pub use rows::{ReadySummary, RowBody, RowView, StatusTone};
pub use run_account::{RunAccount, account_name, agent_name, run_accounts};
pub use saved_pull_requests::{
    Clause, ClauseField, FilterChip, FilterChipTarget, InvalidClause, InvalidLabel, SavedAction,
    SavedField, SavedKind, SavedPullRequests, SavedRow, SavedSnapshot, SavedViewEntry, ViewEditor,
    ViewMove, filter_chips, without_chip,
};
pub use secret_save::{SecretSaveAction, SecretSaveDialog, SecretSaveMenu};
pub use selection_check::{CheckEffect, SELECTION_RECHECK_LIMIT, SelectionChecks};
pub use settings::{
    RepositoryTarget, SettingsDestination, SettingsModel, SettingsPage, SettingsState,
    ShellNavigation, ShellPage, appearance_draft, category_group, page_group, setting_enabled,
};
pub use shell_chrome::{
    ChromeAction, HostLookupReports, RemoteHealth, RemoteHealthBoard, ShellHistory, TabStatus,
    WindowControlAction, reconnected_repository, shares_remote_host,
};
pub use shell_entries::{RepositoryDisplay, repository_display};
pub use sidebar_focus::{
    SidebarFocus, SidebarKey, SidebarRow, SidebarStep, SidebarStop, SidebarTarget, sidebar_rows,
    sidebar_stops,
};
pub use sidebar_layout::{ARRANGEABLE_SECTIONS, SectionDrag, SidebarEdit, SidebarLayout};
pub use sign_in_prompt::{ModelSignIn, SignInAction, SignInPhase, SignInPrompt, SignInView};
pub use sound::{
    LoadedSound, MAX_SOUND_CHANNELS, MAX_SOUND_FRAMES, PcmSound, SPECTRUM_BINS, SPECTRUM_COLUMNS,
    SoundFacts, SoundFault, SoundLoading, SoundNotice, SoundPreview, SoundReady, SoundSamples,
    Spectrum, decode_sound, difference_picture, png_picture, sound_preview, sound_samples,
    spectrum, spectrum_picture,
};
pub use sound_deck::{AFTER_SIDE, BEFORE_SIDE, SoundDeck, SoundDecks, SoundVersions};
pub use source_dialog::{
    CloneTarget, RemoteStep, SourceDialogAction, SourceField, SourceForm, SourceKind,
    clone_directory_name, clone_offers_accounts, cloned_remote_uri, default_clone_folder,
    without_credentials,
};
pub use source_edit::{SourceEditModel, SourceEffect, SourcePhase};
pub use spaces::{
    LinkBlock, SpaceAction, SpaceDialog, SpaceOverview, SpaceRow, SpaceSecret, SpaceState,
    SpaceStep, SpacesModel,
};
pub use split_changes::{SplitAction, SplitBucket, SplitCard, SplitModel, SplitPlans, SplitRow};
pub use stack::{
    StackAction, StackBody, StackBranchRow, StackCandidateNumber, StackCandidateRow, StackCard,
    StackChip, StackCommitLine, StackEmpty, StackEntry, StackFold, StackGrid, StackInspector,
    StackLandDialog, StackLandLine, StackMode, StackModel, StackOutcome, StackOverviewGroup,
    StackPlan, StackPreviewBar, StackRefusal, StackRestoreRow, StackRowChange, StackRowPreview,
    StackSections, StackTableRow, StackTitle, StackTrunkRow, import_issues, landing_summary,
    remote_stack_notice, stack_label, submission_notice,
};
pub use stack_lanes::stack_rails;
pub use stack_operation::{AgentLane, AgentTrack, agent_entries};
pub use stack_plan::{
    PLAN_COMMIT_CANDIDATES, PlacedCommit, PlanCommit, PlanContext, PlanEffect, PlanLayerView,
    PlanSourceKind, SaveNext, StackPlanAction, StackPlanModel, StackPlanView,
};
pub use stash_preview::{StashCommand, StashPart, StashPreview};
pub use submodule_history::{SubmoduleHistory, SubmoduleModalAction, SubmodulePage};
pub use switch_dialog::{SwitchDialogAction, SwitchDialogOperation, SwitchDialogState};
pub use tab_drag::{TAB_DRAG_THRESHOLD_PX, TabDrag, TabDrop, TabRect};
pub use tab_model::{TabEntry, TabKey, TabModel};
pub use terminal_colors::{
    TerminalPaletteColors, terminal_color_hsla, terminal_color_rgb, terminal_palette_colors,
};
pub use terminal_tabs::{
    AgentFolder, AgentFolders, TerminalEndReason, TerminalFolder, TerminalOpenRequest,
    TerminalPanelAction, TerminalTab, TerminalTabId, TerminalTabKind, TerminalTabStatus,
    TerminalTabs, TerminalWriters, take_whole_lines, terminal_line_for_row, terminal_row_for_line,
};
pub use text_flow::{
    HOffset, RowHeights, TextFlow, WrappedText, char_count, columns_for, line_rows, wrapped_rows,
};
pub use thread_anchor::{
    HunkLine, ThreadAnchor, ThreadSlot, anchored_lines, anchored_original, draft_lines, hunk_tail,
    parse_hunk, place,
};
pub use thread_ui::{
    CommentPrompt, CommentPromptKind, CommentRef, HeldComposes, MINIMIZE_CLASSIFIERS, REACTIONS,
    StateGroup, ThreadCompose, ThreadComposeKind, ThreadDisplay, ThreadFilter, ThreadListIntent,
    ThreadUi, ThreadWrite, WriteKey, grouped_threads, thread_slot,
};
pub use tooltip::{TooltipCard, TooltipRow};
pub use unsaved_work::UnsavedWork;
pub use working_tree::{
    ChangeCounts, HunkAction, StashSelection, WorkingChoice, WorkingEffect, WorkingGroup,
    WorkingMutation, WorkingRow, WorkingSection, WorkingSelection, WorkingStatus, WorkingTreeModel,
};
pub use workspace_runtime::repository_insights::period_start;
pub use worktree_health::{WorktreeFailure, WorktreeHealth};
pub use worktree_modal::{
    WorktreeCreateDraft, WorktreeCreateNotice, WorktreeEntry, WorktreeGroup, WorktreeListRow,
    WorktreeModalAction, WorktreeModalModel, update_workspace_plan, worktree_entries,
    worktree_list_rows,
};
pub use worktree_overlap::worktree_overlap_hints;

fn invalid(reason: &str) -> shared_errors::Error {
    shared_errors::Error::Validation { reason: reason.to_owned() }
}

fn watch_summary(failure: &DashboardFailure) -> ::texts::Text {
    if failure.code == shared_errors::Error::DashboardStatusMemoPoisoned.code() {
        copy::STATUS_MEMO_FAILED
    } else {
        copy::WATCH_FAILED
    }
}

fn failure_text(failure: &DashboardFailure) -> String {
    format!("{}: {}", failure.code, failure.detail)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardModel {
    pub rows: Vec<RowView>,
    pub queue: Vec<QueueItem>,
    pub refreshing: bool,
    pub checking: bool,
    pub recent_failure: Option<String>,
    pub watch_failures: BTreeMap<String, (::texts::Text, String)>,
    pub rows_loaded: bool,
    pub empty: Option<EmptyReason>,
    pub total_rows: usize,
    pub preview_truncated: bool,
    pub preview_expanded: bool,
    pub queue_settled: bool,
}

impl DashboardModel {
    pub fn empty() -> Self {
        Self {
            rows: Vec::new(),
            queue: Vec::new(),
            refreshing: false,
            checking: false,
            recent_failure: None,
            watch_failures: BTreeMap::new(),
            rows_loaded: false,
            empty: Some(EmptyReason::Loading),
            total_rows: 0,
            preview_truncated: false,
            preview_expanded: false,
            queue_settled: false,
        }
    }

    pub fn every_row<Tz: TimeZone>(snapshot: &DashboardSnapshot, zone: &Tz) -> Vec<RowView>
    where
        Tz::Offset: Display,
    {
        snapshot.rows.iter().map(|row| rows::row_view(row, snapshot, None, &[], zone)).collect()
    }

    pub fn from_snapshot<Tz: TimeZone>(
        snapshot: &DashboardSnapshot,
        filter: &RecentFilter,
        zone: &Tz,
    ) -> Self
    where
        Tz::Offset: Display,
    {
        let selection = select_recents(snapshot, filter);
        let rows: Vec<RowView> = selection
            .rows
            .iter()
            .map(|row| rows::row_view(row, snapshot, filter.current.as_deref(), &filter.open, zone))
            .collect();
        let has_local_rows = snapshot.rows.iter().any(|row| !row.is_remote());
        let queue_settled = snapshot.generation > 0 && !snapshot.checking();
        Self {
            rows,
            queue: queue::repository_items(&Self::every_row(snapshot, zone)),
            refreshing: snapshot.refreshing,
            checking: snapshot.checking(),
            recent_failure: snapshot.recent_failure.as_ref().map(failure_text),
            watch_failures: snapshot
                .watch_failures
                .iter()
                .map(|(source, failure)| {
                    (source.clone(), (watch_summary(failure), failure_text(failure)))
                })
                .collect(),
            rows_loaded: queue_settled && has_local_rows,
            empty: selection.empty,
            total_rows: selection.total,
            preview_truncated: selection.preview_truncated,
            preview_expanded: selection.preview_expanded,
            queue_settled,
        }
    }

    pub fn row(&self, path: &str) -> Option<&RowView> {
        self.rows.iter().find(|row| row.path == path)
    }
}
pub use commit_identity::{IdentityAction, IdentityForm, IdentityScope};
