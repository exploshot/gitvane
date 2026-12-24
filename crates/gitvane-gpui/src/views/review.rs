use crate::molecules::content_layout as layout;
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use gitvane_core::issue_intake::{IssueCursor, IssueScope};
use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{
    App, AsyncApp, ClickEvent, ClipboardItem, Context, Deferred, DispatchPhase, Entity,
    EventEmitter, FocusHandle, KeyDownEvent, ListAlignment, ListOffset, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollEvent, ScrollHandle,
    SharedString, Subscription, WeakEntity, Window, canvas, div, point, px,
};

use shared_errors::{CredentialStoreUnavailableReason, Error, ReviewCaptureRejection};
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use workspace_runtime::agent_author::PullRequestRef;
use workspace_runtime::pull_request_snapshot::SnapshotPriority;
use workspace_runtime::pull_request_sync_coordinator::SyncEvent;

use crate::atoms::{
    ButtonKind, RangeAction, SearchInput, action_click, button, flow_width_px, jump_to_row,
    keep_top, muted_text, press_if, resize_list, scrolled_rows, split_pane_handle,
};
use crate::copy;
use crate::element_ids::{
    KEY_ESCAPE, REVIEW_COMPOSER_CANCEL_ID, REVIEW_COMPOSER_FIELD_ID, REVIEW_COMPOSER_NOW_ID,
    REVIEW_COMPOSER_SAVE_ID, REVIEW_COMPOSER_SUGGEST_ID, REVIEW_PREVIEW_CARD_KEY,
    REVIEW_PREVIEW_HANDLE_ID, REVIEW_PREVIEW_INSTALL_CONFIRMATION, REVIEW_SIDE_HANDLE_ID,
    REVIEW_TREE_HANDLE_ID,
};
use crate::instrumentation::{
    CONSTELLATION_FIRST_CARD_EVENT, CONSTELLATION_LOAD_STARTED_EVENT, StartupClock,
};
use crate::jobs::{
    BackgroundJobs, JobCanceller, JobOutcome, settle, track, track_cancellable, track_routine,
    tracked_view,
};
use crate::messages::{
    MessageCentre, MessageKey, MessageKind, MessageSeverity, deliver_from_task,
    report_syntax_failures,
};
use crate::model::RepositoryPullRequestsAction;
use crate::model::{
    BlameCommit, BlameModel, CanvasBounds, CardTarget, CheckDetail, CheckLog, CiInsightsBody,
    CommentRef, CommentTarget, CommitCard, ComposerSurface, ConstellationSession,
    DependencyInsightsModel, DependencySettled, DiffEffect, DiffLayout, DraftComposer,
    DraftRecoveryAction, InspectionRequest, LfsDownloadTarget, LineAnchor, LineRange, MarkChange,
    OwnershipEffect, OwnershipGapsModel, PreviewFile, PreviewRuntimeState, ProviderReviewModel,
    PullRequestBarAction, PullRequestBarEffect, PullRequestBarState, PullRequestBarView,
    PullRequestCommand, RangeGesture, RangeSource, Rect, ReviewCheck, ReviewDrafts, ReviewGroups,
    ReviewIntent, ReviewMode, ReviewPanes, ReviewRuns, ReviewSideTab, ReviewStackNav, ReviewTarget,
    ReviewVerdict, SplitDrag, SplitSide, StatusEffect, SubmitRoute, ThreadCompose,
    ThreadComposeKind, ThreadWrite, WriteKey, canvas_centre, failure_detail,
    files_failure_reportable, node_file, ownership_window_start, patch_download_name,
    prepare_files, read_files, refused, replay_held, split_status_diagnostics, thread_slot,
};
use crate::model::{
    CardHunk, CardNote, CardRows, CardThread, CommentPrompt, GroupFile, PictureId,
    ReviewAvailability, ReviewThread, ReviewThreadsStatus,
};
use crate::molecules::{
    DraftEditor, DraftEditorExtra, GapAction, HashAction, IssueClick, IssueOpen, TicketLinks,
    draft_editor, hovercard_host, keyed_hover, preview_runtime_hovercard,
};
use crate::organisms::{
    BlameTools, CanvasAction, CanvasHandler, CardHover, CheckLogModal, CloseAction,
    ComposerBuilder, DependencyLens, DetailPlacement, DiffViewer, FocusAction, HunkAction,
    HunkStepAction, LayoutAction, LfsDownloadAction, NodeCanvas, PendingEdit, PullRequestDetail,
    RepositoryPullRequestsHandler, RerunUi, ReviewAction, ReviewGutters, ReviewHandler,
    ReviewMarkControl, ReviewSide, ReviewSubmitDialog, ReviewWorkspace, VerdictControl,
    check_log_modal, diff_viewer, discard_confirmation, node_canvas, pull_request_detail,
    pull_request_detail_loading, revert_hunk_action, review_preview_dock, review_submit_dialog,
    review_workspace, scrim_modal, stack_modal, step_hunk,
};
use crate::organisms::{CardReview, ThreadAction, ThreadIntent};
use crate::picker::picked_save_path;
use crate::runtime::review_hotspots::LinkedRepository;
use crate::runtime::{RepositoryRuntime, ReviewStream, RuntimeFuture, is_remote_path};
use crate::shortcuts::{
    REVIEW_NEXT_PULL_REQUEST_ID, REVIEW_PREVIOUS_PULL_REQUEST_ID, ShortcutRegistry,
};
use crate::theme;
use crate::views::diff_images::{load_diff_images, load_diff_uassets};
use crate::views::pane_persistence::PanePersistence;
use crate::views::{
    BlameCardParts, BlameHost, RepositoryView, dependency_card_host, dependency_token_hover,
    drive_hover_card, open_external, pull_request_command_work, spawn_ci_insights,
    spawn_merge_options, spawn_pull_request_command, spawn_reviewer_search, spawn_token_releases,
};
use providers::review_capture::GITHUB_REVIEW_FILES_PAGE_CEILING;
use review_analysis::WalkUnit;
use shared_types::provider::{
    ProviderCheck, ProviderPullRequestAction, ProviderPullRequestActionRequest, ProviderRepository,
    ProviderReviewStatus, ProviderReviewSubmit,
};
use shared_types::{
    AgentRunId, DiffLine, DiffSide, DiffTarget, LfsDownloadRequest, LfsPreviewUse,
    ReviewAnalysisScope, ReviewNodeId, ReviewRepositoryProgress,
};
use tokio::sync::{broadcast, mpsc, watch};

const REVIEW_DIAGNOSTICS_GROUP: &str = "review-diagnostics:";
const REVIEW_CHECKS_FAILURE_GROUP: &str = "review-checks-failure:";
const REVIEW_STATUS_DIAGNOSTICS_GROUP: &str = "review-status-diagnostics:";
const REVIEW_DEPENDENCIES_GROUP: &str = "review-dependencies:";
const REVIEW_FILES_CAPPED_GROUP: &str = "review-files-capped:";
const REVIEW_IMAGE_UNLINKED_GROUP: &str = "review-image-unlinked:";
const STATUS_RELOAD_LIMIT: u32 = 2;
const LOCAL_REVIEW_FILES_FALLBACK: &str =
    "local review files unavailable, paging provider files instead";

#[derive(Clone, Copy, PartialEq, Eq)]
enum SnapshotWake {
    Synced,
    Changed,
    Closed,
}

#[derive(Clone, Copy)]
enum Advance {
    File(usize),
    Card { unit: usize, from: Option<usize> },
}

#[derive(PartialEq)]
enum CheckJump {
    AtTop,
    FirstError,
}

pub enum ReviewEvent {
    Closed,
    OpenRepository,
    OpenReview(ReviewTarget),
    StepReview(ReviewTarget),
    OpenPreview { common: PathBuf, number: u64 },
    OpenAgentRun { common: PathBuf, run: AgentRunId },
    Submitted { target: ReviewTarget, verdict: ReviewVerdict },
    OfflineStateChanged,
    ShowRepository(Entity<RepositoryView>),
}

struct UnsentReview {
    verdict: ReviewVerdict,
    body: String,
}

fn requires_linked_repository(error: &Error) -> bool {
    matches!(
        error,
        Error::RepositoryNotInSession { .. }
            | Error::ReviewCapture { reason: ReviewCaptureRejection::LocalRepositoryRequired }
    )
}

enum PendingJump {
    Line(String, u32),
    Thread(Arc<ReviewThread>),
}

pub struct ReviewView {
    runtime: RepositoryRuntime,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    model: ProviderReviewModel,
    drafts: ReviewDrafts,
    thread_compose: Option<ThreadCompose>,
    confirming_pending_delete: bool,
    threads_writing: HashSet<WriteKey>,
    scroll: ScrollHandle,
    pending_jump: Option<PendingJump>,
    tree_scroll: ScrollHandle,
    side_list: ListState,
    close_focus: FocusHandle,
    diff_focused: bool,
    submit_focus: FocusHandle,
    panes: Entity<ReviewPanes>,
    pane_persistence: PanePersistence,
    drag: Option<SplitDrag>,
    autoscroll_at: Option<Instant>,
    escape_watch: Option<Subscription>,
    loading: bool,
    linked: Option<LinkedRepository>,
    noticed: HashSet<&'static str>,
    credential_pending: bool,
    overflow_open: bool,
    verdict_menu_open: bool,
    issue_read: u64,
    issue_writes_pending: usize,
    mode: ReviewMode,
    constellation: ConstellationSession,
    card_range: LineRange,
    card_hunks: HashMap<usize, CardHunk>,
    constellation_generation: u64,
    constellation_clock: Option<StartupClock>,
    constellation_head: Option<String>,
    canvas_bounds: CanvasBounds,
    canvas_focus: FocusHandle,
    analysis: Option<ReviewIntent>,
    analysis_groups: ReviewGroups,
    stack: ReviewStackNav,
    stack_open: bool,
    agent_runs: ReviewRuns,
    ownership: OwnershipGapsModel,
    ownership_subscription: Option<crate::runtime::index_ready::IndexSubscription>,
    saving_marks: bool,
    check_detail: CheckDetail,
    check_jump: CheckJump,
    check_log_scroll: ScrollHandle,
    check_log_generation: u64,
    check_log_ticks: u32,
    check_log_find: Option<SearchInput>,
    check_log_find_focus_pending: bool,
    check_log_focus: FocusHandle,
    check_log_focus_pending: bool,
    ci: Option<CiInsightsBody>,
    ci_generation: u64,
    preview_runtime: PreviewRuntimeState,
    preview_card: CommitCard,
    install_confirm: bool,
    bar: PullRequestBarState,
    repository: Option<WeakEntity<RepositoryView>>,
    repository_watch: Option<Subscription>,
    dependencies: DependencyInsightsModel,
    dependency_card: CommitCard,
    blame: BlameModel,
    blame_card: CommitCard,
    files_settled: bool,
    reloaded_head: Option<String>,
    snapshot_key: Option<PullRequestSnapshotKey>,
    checks_opening: Option<u64>,
}

impl BlameHost for ReviewView {
    fn blame_model(&self) -> &BlameModel {
        &self.blame
    }

    fn blame_model_mut(&mut self) -> &mut BlameModel {
        &mut self.blame
    }

    fn blame_card(&self) -> &CommitCard {
        &self.blame_card
    }

    fn blame_card_mut(&mut self) -> &mut CommitCard {
        &mut self.blame_card
    }

    fn blame_messages(&self) -> &Entity<MessageCentre> {
        &self.messages
    }

    fn start_blame(&mut self, request: InspectionRequest, cx: &mut Context<Self>) {
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            self.reset_blame();
            self.messages
                .update(cx, |messages, cx| messages.push(copy::BLAME_NEEDS_REPOSITORY, None, cx));
            return;
        };
        let generation = request.generation;
        let loading = self.runtime.file_blame(path, request);
        self.spawn_tracked(copy::JOB_LOADING_BLAME, loading, cx, move |view, outcome, cx| {
            view.apply_blame(generation, outcome, cx)
        });
    }

    fn blame_card_parts(&self, commit: &BlameCommit, _: &mut Context<Self>) -> BlameCardParts<'_> {
        let on_copy: HashAction = Rc::new(|text: &str, cx: &mut App| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()))
        });
        BlameCardParts::without_issues(self.model.picture_of(&commit.email), on_copy)
    }
}

impl EventEmitter<ReviewEvent> for ReviewView {}

tracked_view!(ReviewView);

impl ReviewView {
    pub fn new(
        runtime: RepositoryRuntime,
        target: ReviewTarget,
        messages: Entity<MessageCentre>,
        jobs: Entity<BackgroundJobs>,
        repository: Option<Entity<RepositoryView>>,
        panes: Entity<ReviewPanes>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            pane_persistence: PanePersistence::new(
                runtime.review_pane_widths(),
                {
                    let runtime = runtime.clone();
                    move |widths| runtime.save_review_pane_widths(widths)
                },
                [copy::REVIEW_PANES_RESTORE_FAILED, copy::REVIEW_PANES_SAVE_FAILED],
                messages.clone(),
                |view: &mut Self, saved, cx| {
                    view.panes.update(cx, |panes, _| panes.restore(saved));
                },
                cx,
            ),
            runtime,
            messages,
            jobs,
            model: ProviderReviewModel::new(target),
            drafts: ReviewDrafts::default(),
            thread_compose: None,
            confirming_pending_delete: false,
            threads_writing: HashSet::new(),
            scroll: ScrollHandle::new(),
            pending_jump: None,
            tree_scroll: ScrollHandle::new(),
            side_list: ListState::new(0, ListAlignment::Top, px(theme::LIST_OVERDRAW_PX))
                .measure_all(),
            close_focus: cx.focus_handle(),
            diff_focused: false,
            submit_focus: cx.focus_handle(),
            panes,
            drag: None,
            autoscroll_at: None,
            escape_watch: None,
            loading: false,
            linked: None,
            noticed: HashSet::new(),
            credential_pending: false,
            overflow_open: false,
            verdict_menu_open: false,
            issue_read: 0,
            issue_writes_pending: 0,
            mode: ReviewMode::Files,
            constellation: ConstellationSession::default(),
            card_range: LineRange::default(),
            card_hunks: HashMap::new(),
            constellation_generation: 0,
            constellation_clock: None,
            constellation_head: None,
            canvas_bounds: Rc::new(Cell::new(Rect::default())),
            canvas_focus: cx.focus_handle(),
            analysis: None,
            analysis_groups: ReviewGroups::default(),
            stack: ReviewStackNav::default(),
            stack_open: false,
            agent_runs: ReviewRuns::default(),
            ownership: OwnershipGapsModel::default(),
            ownership_subscription: None,
            saving_marks: false,
            check_detail: CheckDetail::default(),
            check_jump: CheckJump::AtTop,
            check_log_scroll: ScrollHandle::new(),
            check_log_generation: 0,
            check_log_ticks: 0,
            check_log_find: None,
            check_log_find_focus_pending: false,
            check_log_focus: cx.focus_handle(),
            check_log_focus_pending: false,
            ci: None,
            ci_generation: 0,
            preview_runtime: PreviewRuntimeState::default(),
            preview_card: CommitCard::default(),
            install_confirm: false,
            bar: PullRequestBarState::default(),
            repository: None,
            repository_watch: None,
            dependencies: DependencyInsightsModel::default(),
            dependency_card: CommitCard::default(),
            blame: BlameModel::default(),
            blame_card: CommitCard::default(),
            files_settled: false,
            reloaded_head: None,
            snapshot_key: None,
            checks_opening: None,
        };
        cx.on_release(|view, cx| {
            if let Some(key) = view.snapshot_key.take() {
                view.close_snapshot_stream(&key, cx);
            }
            let number = view.model.target().number;
            if let Some(repository) = view.repository.as_ref().and_then(WeakEntity::upgrade) {
                repository.update(cx, |repository, cx| repository.leave_preview(number, cx));
            }
        })
        .detach();
        if let Some(repository) = repository {
            view.attach_repository(repository, cx);
        }
        view.load(cx);
        view.load_constellation(cx);
        view.probe_preview_runtime(cx);
        view
    }

    fn close_snapshot_stream(&self, key: &PullRequestSnapshotKey, cx: &mut App) {
        if let Err(error) = self.runtime.close_review_stream(key) {
            self.messages.update(cx, |messages, cx| {
                messages.push_error(copy::REVIEW_FILES_FAILED, &error, cx)
            });
        }
    }

    fn refresh_merge_options(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(row) = self.model.pull_request_row().cloned() else { return };
        let Some(revision) = self.bar.begin_merge_options(&row, force) else { return };
        spawn_merge_options(
            revision,
            Ok(self.runtime.merge_options(&row)),
            self.messages.clone(),
            |view: &mut Self| &mut view.bar,
            cx,
        );
    }

    fn report(&self, summary: &'static str, error: &Error, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| messages.push_error(summary, error, cx));
    }

    fn repository(
        &self,
        summary: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<ProviderRepository> {
        match self.model.target().repository() {
            Ok(repository) => Some(repository),
            Err(error) => {
                self.report(summary, &error, cx);
                None
            }
        }
    }

    fn visible_files(&self) -> Vec<String> {
        let window = scrolled_rows(&self.tree_scroll, self.model.rows().len(), theme::ROW_H_PX);
        self.model.visible_paths(window)
    }

    fn absorb_files(&mut self, from: usize, cx: &mut Context<Self>) {
        self.share_reviewed_files(cx);
        let generation = self.model.generation();
        let files = self.model.files_from(from);
        let visible = self.visible_files();
        let reading = cx.background_spawn(async move { read_files(&files, &visible) });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let readability = reading.await;
            let Some(view) = this.upgrade() else { return };
            view.update(cx, |view, cx| {
                if let Some((drawable, errors)) =
                    view.model.settle_readability(generation, readability)
                {
                    view.show_readability(drawable, errors, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn show_readability(
        &mut self,
        drawable: HashSet<String>,
        errors: Vec<Error>,
        cx: &mut Context<Self>,
    ) {
        for error in errors {
            self.report(copy::REVIEW_DIFF_FAILED, &error, cx);
        }
        self.constellation.extend_drawable(drawable);
    }

    fn report_diagnostics(
        &self,
        prefix: &str,
        summary: &'static str,
        lines: &[String],
        cx: &mut Context<Self>,
    ) {
        let target = self.model.target();
        let group = format!("{prefix}{}#{}", target.full_path, target.number);
        let code = lines.concat();
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group_except(&group, &[code.as_str()], cx);
            if !lines.is_empty() {
                let kind = MessageKind::PullRequestNotice;
                let key = MessageKey { group, kind, code: Some(code) };
                messages.push_keyed_lines_in(
                    key,
                    MessageSeverity::Warning,
                    None,
                    summary,
                    lines,
                    cx,
                );
            }
        });
    }

    fn report_checks_failure(&self, lines: &[String], cx: &mut Context<Self>) {
        let target = self.model.target();
        let group = format!("{REVIEW_CHECKS_FAILURE_GROUP}{}#{}", target.full_path, target.number);
        self.messages.update(cx, |messages, cx| {
            if lines.is_empty() {
                messages.dismiss_group(&group, cx);
            } else {
                messages.push_keyed_lines_in(
                    MessageKey::bare(group, MessageKind::PullRequestLoadFailed),
                    MessageSeverity::Error,
                    None,
                    copy::REVIEW_CHECKS_LOAD_FAILED,
                    lines,
                    cx,
                );
            }
        });
    }

    fn apply_checks(&mut self, status: &ProviderReviewStatus, cx: &mut Context<Self>) {
        self.model.refresh_checks(status);
        self.refresh_check_detail(cx);
        self.report_checks_failure(&split_status_diagnostics(status).0, cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.ownership_subscription = None;
        self.ownership.reset();
        let generation = self.model.begin();
        self.files_settled = false;
        self.load_drafts(cx);
        self.loading = true;
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED, cx) else {
            self.loading = false;
            self.model.fail(generation);
            return;
        };
        let loading = self.runtime.provider_review(repository, self.model.target().number);
        self.spawn_tracked(copy::JOB_LOADING_REVIEW, loading, cx, move |view, outcome, cx| {
            if view.model.admits(generation) {
                view.loading = false;
                view.credential_pending = matches!(
                    &outcome,
                    Err(Error::CredentialStoreUnavailable {
                        reason: CredentialStoreUnavailableReason::PromptPending
                    })
                );
            }
            match outcome {
                Ok(detail) => {
                    let diagnostics: Vec<String> = detail
                        .diagnostics
                        .iter()
                        .map(|diagnostic| diagnostic.message.clone())
                        .collect();
                    let applied = view.model.apply(generation, detail);
                    if !matches!(applied, Ok(false)) {
                        view.report_diagnostics(
                            REVIEW_DIAGNOSTICS_GROUP,
                            copy::REVIEW_DIAGNOSTICS,
                            &diagnostics,
                            cx,
                        );
                    }
                    match applied {
                        Ok(true) => {
                            view.refresh_check_detail(cx);
                            view.select(0, cx);
                            view.sync_blame(cx);
                            view.constellation.set_drawable(HashSet::new());
                            view.absorb_files(0, cx);
                            view.reconcile_constellation_head(cx);
                            view.load_comments(generation, cx);
                            view.load_review_marks(false, cx);
                            view.load_stored_issues(generation, cx);
                            view.load_linked_repository(cx);
                            view.load_status(generation, 0, cx);
                            view.refresh_merge_options(true, cx);
                        }
                        Ok(false) => {}
                        Err(error) => view.report(copy::REVIEW_DIFF_FAILED, &error, cx),
                    }
                }
                Err(error) => {
                    if view.model.fail(generation) {
                        view.report(copy::REVIEW_LOAD_FAILED, &error, cx);
                    }
                }
            }
        });
        cx.notify();
    }

    fn load_status(&mut self, generation: u64, attempt: u32, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED, cx) else {
            return;
        };
        let loading = self.runtime.provider_review_status(repository, self.model.target().number);
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_STATUS,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(status) => {
                    let (checks_failures, diagnostics) = split_status_diagnostics(&status);
                    match view.model.apply_status(generation, status) {
                        StatusEffect::Applied => {
                            view.refresh_check_detail(cx);
                            view.report_checks_failure(&checks_failures, cx);
                            view.report_diagnostics(
                                REVIEW_STATUS_DIAGNOSTICS_GROUP,
                                copy::REVIEW_DIAGNOSTICS,
                                &diagnostics,
                                cx,
                            );
                        }
                        StatusEffect::Superseded => {}
                        StatusEffect::HeadMoved if attempt < STATUS_RELOAD_LIMIT => {
                            view.load_status(generation, attempt + 1, cx);
                        }
                        StatusEffect::HeadMoved => {
                            let moved = Error::Validation {
                                reason: copy::REVIEW_STATUS_HEAD_MOVED.to_owned(),
                            };
                            view.report(copy::REVIEW_LOAD_FAILED, &moved, cx);
                        }
                    }
                }
                Err(error) => {
                    if view.model.admits(generation) {
                        view.report(copy::REVIEW_LOAD_FAILED, &error, cx);
                    }
                }
            },
        );
    }

    fn reload_drafts_if_pending(&mut self, cx: &mut Context<Self>) {
        if self.drafts.take_reload() {
            self.load_drafts(cx);
        }
    }

    fn load_drafts(&mut self, cx: &mut Context<Self>) {
        let Some(generation) = self.drafts.begin_load() else {
            return;
        };
        let loading = self.runtime.load_review_drafts(self.model.target().workspace_review());
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_DRAFTS,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(snapshot) => match view.drafts.apply(generation, snapshot) {
                    Ok(()) => view.drafts_changed(),
                    Err(error) => {
                        view.drafts.fail(generation);
                        view.report(copy::REVIEW_DRAFT_MARKS_FAILED, &error, cx);
                    }
                },
                Err(error) => {
                    if view.drafts.fail(generation) {
                        view.report(copy::REVIEW_DRAFTS_LOAD_FAILED, &error, cx);
                    }
                }
            },
        );
        cx.notify();
    }

    fn range_gesture(&mut self, gesture: RangeGesture, cx: &mut Context<Self>) {
        if self.draft_saving() {
            return;
        }
        if gesture == RangeGesture::Clear {
            self.autoscroll_at = None;
            self.cancel_draft_composer(cx);
            cx.notify();
        } else {
            let target = self.model.diff_mut().range_gesture(gesture);
            self.compose(target, ComposerSurface::Diff, cx);
        }
        self.sync_escape_watch(cx);
    }

    fn card_range_gesture(&mut self, gesture: RangeGesture, cx: &mut Context<Self>) {
        if self.draft_saving() {
            return;
        }
        let source = CardLines { constellation: &self.constellation, hunks: &self.card_hunks };
        let target = self.card_range.apply(&source, gesture);
        self.compose(target, ComposerSurface::Dialog, cx);
        self.sync_escape_watch(cx);
    }

    fn range_held(&self) -> bool {
        self.model.diff().range_held() || self.card_range.held()
    }

    fn draft_saving(&self) -> bool {
        self.drafts.composer().is_some_and(DraftComposer::saving)
    }

    fn refuse_open_edit(&mut self, summary: &'static str, cx: &mut Context<Self>) -> bool {
        let open = self.drafts.inline_open() || self.draft_saving();
        if open {
            let error = Error::Validation { reason: copy::REVIEW_DRAFT_COMPOSER_OPEN.to_owned() };
            self.report(summary, &error, cx);
        }
        open
    }

    fn compose(
        &mut self,
        target: Option<CommentTarget>,
        surface: ComposerSurface,
        cx: &mut Context<Self>,
    ) {
        if target.is_some() && self.refuse_open_edit(copy::REVIEW_DRAFT_SAVE_FAILED, cx) {
            return;
        }
        if let Some(target) = target.filter(|_| self.drafts.can_comment()) {
            self.drafts.compose(target, surface);
            self.model.form_mut().close();
            self.drafts_changed();
        }
        cx.notify();
    }

    fn card_notes(&self, unit: &WalkUnit) -> Vec<CardNote> {
        let Some(range) = unit.lines else {
            return Vec::new();
        };
        self.drafts.notes_on(&unit.path, range)
    }

    fn card_threads(&self, unit: &WalkUnit) -> Vec<CardThread> {
        match unit.lines {
            Some(range) => self.model.threads_on(&unit.path, range),
            None => Vec::new(),
        }
    }

    fn card_review(&self, unit: &WalkUnit) -> CardReview {
        CardReview {
            progress: self
                .model
                .marks_available()
                .then(|| self.model.marks().progress(&unit.nodes)),
            notes: self.card_notes(unit),
            threads: self.card_threads(unit),
            saving: self.saving_marks,
            range: self.card_range,
        }
    }

    fn revert_target(&self) -> Option<DiffTarget> {
        let request = self.model.request()?;
        let new_sha = request.head_oid.clone();
        Some(match &request.base_oid {
            Some(old_sha) => DiffTarget::TreeToTree { old_sha: old_sha.clone(), new_sha },
            None => DiffTarget::EmptyTreeToTree { new_sha },
        })
    }

    fn revert_hunk(&mut self, file: usize, hunk: usize, cx: &mut Context<Self>) {
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            return;
        };
        let operation = self
            .revert_target()
            .and_then(|target| self.model.diff().revert_operation(&target, file, hunk));
        let Some(operation) = operation else {
            return;
        };
        let reverting = self.runtime.mutate_all(path, vec![operation]);
        self.spawn_tracked(copy::JOB_REVERTING_HUNK, reverting, cx, |view, outcome, cx| {
            if let Err(error) = outcome {
                view.report(copy::HUNK_REVERT_FAILED, &error, cx);
            }
        });
    }

    fn revert_action(&self, cx: &mut Context<Self>) -> Option<HunkAction> {
        let entity = cx.entity();
        (self.linked.is_some() && self.revert_target().is_some())
            .then(|| revert_hunk_action(entity, Self::revert_hunk))
    }

    fn save_draft_comment(&mut self, cx: &mut Context<Self>) {
        let Some(head) = self.current_head() else {
            return;
        };
        let base = self.model.request().and_then(|request| request.base_oid.clone());
        let save = match self.drafts.begin_save(base, head) {
            Ok(save) => save,
            Err(error) => return self.report(copy::REVIEW_DRAFT_SAVE_FAILED, &error, cx),
        };
        let saving =
            self.runtime.save_review_draft_comment(self.model.target().workspace_review(), save);
        self.spawn_tracked(copy::JOB_SAVING_REVIEW_DRAFT, saving, cx, |view, outcome, cx| {
            let added = view.drafts.composer().is_some();
            let resave = match view.drafts.finish_save(outcome) {
                Ok(()) => {
                    if added {
                        view.model.diff_mut().clear_range();
                        view.card_range.clear();
                    }
                    view.drafts.inline_open()
                }
                Err(error) => {
                    view.report(copy::REVIEW_DRAFT_SAVE_FAILED, &error, cx);
                    false
                }
            };
            view.drafts_changed();
            view.reload_drafts_if_pending(cx);
            if resave {
                view.save_draft_comment(cx);
            }
        });
    }

    fn delete_draft_comment(&mut self, index: usize, cx: &mut Context<Self>) {
        let id = match self.drafts.begin_delete(index) {
            Ok(id) => id,
            Err(error) => return self.report(copy::REVIEW_DRAFT_DELETE_FAILED, &error, cx),
        };
        let deleting = self.runtime.delete_review_draft_comment(id.clone());
        self.spawn_tracked(
            copy::JOB_DELETING_REVIEW_DRAFT,
            deleting,
            cx,
            move |view, outcome, cx| {
                if let Err(error) = view.drafts.finish_delete(&id, outcome) {
                    view.report(copy::REVIEW_DRAFT_DELETE_FAILED, &error, cx);
                }
                view.drafts_changed();
                view.reload_drafts_if_pending(cx);
            },
        );
    }

    fn recover_draft(&mut self, action: DraftRecoveryAction, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_DRAFT_RECOVERY_FAILED, cx) else {
            return;
        };
        let number = self.model.target().number;
        let request = match self.drafts.begin_recovery(action, repository, number) {
            Ok(Some(request)) => request,
            Ok(None) => return,
            Err(error) => return self.report(copy::REVIEW_DRAFT_RECOVERY_FAILED, &error, cx),
        };
        let recovering = self.runtime.recover_review_draft(request);
        self.spawn_tracked(
            copy::JOB_RECOVERING_REVIEW_DRAFT,
            recovering,
            cx,
            |view, outcome, cx| {
                view.drafts.finish_operation();
                match outcome {
                    Ok(Some(detail)) => view.messages.update(cx, |messages, cx| {
                        messages.push_lines(
                            MessageSeverity::Info,
                            copy::REVIEW_DRAFT_RECONCILED,
                            &[detail],
                            cx,
                        )
                    }),
                    Ok(None) => {}
                    Err(error) => view.report(copy::REVIEW_DRAFT_RECOVERY_FAILED, &error, cx),
                }
                view.reload_drafts_if_pending(cx);
            },
        );
    }

    fn drafts_changed(&mut self) {
        let optional = self.drafts.count() > 0;
        self.model.form_mut().set_summary_optional(optional);
        self.model.diff_mut().set_draft_marks(self.drafts.draft_marks());
        let anchor = self.drafts.diff_composer().map(DraftComposer::anchor);
        self.model.diff_mut().set_composer(anchor);
    }

    fn cancel_draft_composer(&mut self, cx: &mut Context<Self>) {
        self.drafts.close_composer();
        if self.drafts.composer().is_none() {
            self.model.diff_mut().clear_range();
            self.card_range.clear();
        }
        self.drafts_changed();
        self.sync_escape_watch(cx);
    }

    fn discard_draft_composer(&mut self, cx: &mut Context<Self>) {
        let unsaved = self
            .drafts
            .diff_composer()
            .is_some_and(|composer| !composer.saving() && !composer.body().trim().is_empty());
        self.cancel_draft_composer(cx);
        if unsaved {
            self.messages
                .update(cx, |messages, cx| messages.push_warning(copy::REVIEW_DRAFT_DISCARDED, cx));
        }
    }

    fn load_remaining_files(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.model.pending_files_cursor().is_none() {
            self.files_settled = true;
            self.load_dependencies(cx);
            if self.snapshot_key.is_none() {
                self.stream_snapshot_checks(generation, cx);
            }
            return;
        }
        if self.linked.is_some() {
            self.model.mark_files_capped();
            self.files_settled = true;
            self.load_dependencies(cx);
            if self.snapshot_key.is_none() {
                self.stream_snapshot_checks(generation, cx);
            }
            return;
        }
        self.stream_snapshot_files(generation, cx);
    }

    fn stream_snapshot_files(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED, cx) else {
            self.files_settled = true;
            self.load_dependencies(cx);
            return;
        };
        let opening = self.runtime.open_review_stream(
            repository,
            self.model.target().number,
            self.snapshot_priority(),
        );
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let job = jobs.update(cx, |jobs, cx| jobs.start(copy::JOB_LOADING_REVIEW_FILES, cx));
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut following = None;
            let outcome = match opening.await {
                Ok(mut stream) => match this.upgrade() {
                    Some(view) => {
                        view.update(cx, |view, cx| {
                            if let Some(previous) = view.snapshot_key.replace(stream.key.clone()) {
                                view.close_snapshot_stream(&previous, cx);
                            }
                        });
                        let followed = Self::follow_snapshot(
                            &this,
                            &runtime,
                            &mut stream,
                            generation,
                            job,
                            cx,
                        )
                        .await;
                        following = Some(stream);
                        followed
                    }
                    None => {
                        if let Err(error) = runtime.close_review_stream(&stream.key) {
                            messages.update(cx, |messages, cx| {
                                messages.push_error(copy::REVIEW_FILES_FAILED, &error, cx)
                            });
                        }
                        Ok(None)
                    }
                },
                Err(error) => Err(error),
            };
            let finished = if outcome.is_ok() { JobOutcome::Finished } else { JobOutcome::Failed };
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.model.admits(generation) {
                        view.settle_streamed_files(outcome, cx);
                    }
                    cx.notify();
                });
            }
            settle(&jobs, &messages, job, finished, cx);
            if let Some(mut stream) = following {
                Self::follow_external_writes(&this, &runtime, &mut stream, generation, cx).await;
            }
        })
        .detach();
    }

    fn stream_snapshot_checks(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.checks_opening == Some(generation) {
            return;
        }
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED, cx) else {
            return;
        };
        let opening = self.runtime.open_review_stream(
            repository,
            self.model.target().number,
            self.snapshot_priority(),
        );
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        self.checks_opening = Some(generation);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let opened = opening.await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.checks_opening == Some(generation) {
                        view.checks_opening = None;
                    }
                    if let Ok(stream) = &opened
                        && let Some(previous) = view.snapshot_key.replace(stream.key.clone())
                    {
                        view.close_snapshot_stream(&previous, cx);
                    }
                });
            }
            let followed = match opened {
                Ok(mut stream) => {
                    if this.upgrade().is_none() {
                        runtime.close_review_stream(&stream.key)
                    } else {
                        Self::follow_checks(&this, &runtime, &mut stream, generation, cx).await
                    }
                }
                Err(error) => Err(error),
            };
            if let Err(error) = followed {
                messages.update(cx, |messages, cx| {
                    messages.push_error(copy::REVIEW_LOAD_FAILED, &error, cx)
                });
            }
        })
        .detach();
    }

    async fn follow_checks(
        this: &WeakEntity<Self>,
        runtime: &RepositoryRuntime,
        stream: &mut ReviewStream,
        generation: u64,
        cx: &mut AsyncApp,
    ) -> shared_errors::Result<()> {
        loop {
            if !Self::reload_snapshot_checks(this, runtime, &stream.key, generation, cx).await? {
                return Ok(());
            }
            if matches!(
                Self::await_sync_change(&mut stream.events, &stream.key).await,
                Ok(SnapshotWake::Closed)
            ) {
                return Ok(());
            }
        }
    }

    async fn reload_snapshot_checks(
        this: &WeakEntity<Self>,
        runtime: &RepositoryRuntime,
        key: &PullRequestSnapshotKey,
        generation: u64,
        cx: &mut AsyncApp,
    ) -> shared_errors::Result<bool> {
        let checks = runtime.review_snapshot_checks(key.clone()).await?;
        let Some(view) = this.upgrade() else { return Ok(false) };
        Ok(view.update(cx, |view, cx| {
            let admitted = view.model.admits(generation);
            if admitted {
                view.apply_snapshot_checks(&checks, cx);
            }
            admitted
        }))
    }

    async fn follow_snapshot(
        this: &WeakEntity<Self>,
        runtime: &RepositoryRuntime,
        stream: &mut ReviewStream,
        generation: u64,
        job: u64,
        cx: &mut AsyncApp,
    ) -> shared_errors::Result<Option<String>> {
        let mut settled = None;
        loop {
            let admitted =
                Self::reload_snapshot_files(this, runtime, &stream.key, generation, Some(job), cx)
                    .await?;
            if !admitted {
                return Ok(None);
            }
            match settled {
                Some(SnapshotWake::Synced) => {
                    return runtime.review_snapshot_head(stream.key.clone()).await;
                }
                Some(_) => return Ok(None),
                None => {}
            }
            let wake = Self::await_sync_change(&mut stream.events, &stream.key).await?;
            settled = Some(wake).filter(|wake| *wake != SnapshotWake::Changed);
        }
    }

    async fn follow_external_writes(
        this: &WeakEntity<Self>,
        runtime: &RepositoryRuntime,
        stream: &mut ReviewStream,
        generation: u64,
        cx: &mut AsyncApp,
    ) {
        loop {
            let outcome = match Self::await_sync_change(&mut stream.events, &stream.key).await {
                Ok(SnapshotWake::Closed) => return,
                Ok(_) => {
                    Self::reload_snapshot_files(this, runtime, &stream.key, generation, None, cx)
                        .await
                }
                Err(error) => Err(error),
            };
            match outcome {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => {
                    let Some(view) = this.upgrade() else { return };
                    let admitted = view.update(cx, |view, cx| {
                        let admitted = view.model.admits(generation);
                        if admitted && files_failure_reportable(&error, view.model.file_count()) {
                            view.report(copy::REVIEW_FILES_FAILED, &error, cx);
                        }
                        admitted
                    });
                    if !admitted {
                        return;
                    }
                }
            }
        }
    }

    async fn reload_snapshot_files(
        this: &WeakEntity<Self>,
        runtime: &RepositoryRuntime,
        key: &PullRequestSnapshotKey,
        generation: u64,
        job: Option<u64>,
        cx: &mut AsyncApp,
    ) -> shared_errors::Result<bool> {
        let head = this.upgrade().and_then(|view| {
            view.read_with(cx, |view, _| view.model.head_oid().map(str::to_owned))
        });
        let Some(head) = head else { return Ok(false) };
        let files = runtime.review_snapshot_files(key.clone(), head).await?;
        let Some(view) = this.upgrade() else { return Ok(false) };
        let known: HashSet<String> =
            view.read_with(cx, |view, _| view.model.file_paths().into_iter().collect());
        let prepared = cx.background_spawn(async move { prepare_files(known, files) }).await;
        let admitted = view.update(cx, |view, cx| {
            let outcome =
                prepared.and_then(|prepared| view.model.append_files(generation, prepared))?;
            let admitted = outcome.is_some();
            if let Some((drawable, errors)) = outcome {
                view.show_readability(drawable, errors, cx);
                if let Some(job) = job {
                    view.report_files_progress(job, view.model.files_progress(), cx);
                }
                cx.notify();
            }
            Ok::<_, Error>(admitted)
        })?;
        if admitted {
            Self::reload_snapshot_checks(this, runtime, key, generation, cx).await
        } else {
            Ok(false)
        }
    }

    async fn await_sync_change(
        events: &mut broadcast::Receiver<SyncEvent>,
        key: &PullRequestSnapshotKey,
    ) -> shared_errors::Result<SnapshotWake> {
        loop {
            match events.recv().await {
                Ok(SyncEvent::Synced(synced)) if &synced == key => {
                    return Ok(SnapshotWake::Synced);
                }
                Ok(SyncEvent::SnapshotChanged(changed)) if &changed == key => {
                    return Ok(SnapshotWake::Changed);
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    return Ok(SnapshotWake::Changed);
                }
                Ok(SyncEvent::Failed { key: failed, error }) if &failed == key => {
                    return Err(Error::clone(&error));
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Closed) => return Ok(SnapshotWake::Closed),
            }
        }
    }

    fn report_files_progress(
        &self,
        job: u64,
        progress: shared_errors::Result<(u32, Option<u32>)>,
        cx: &mut Context<Self>,
    ) {
        let reported = progress.and_then(|(loaded, total)| {
            self.jobs.update(cx, |jobs, cx| jobs.report(job, loaded, total, cx))
        });
        if let Err(error) = reported {
            self.report(copy::REVIEW_FILES_FAILED, &error, cx);
        }
    }

    fn repository_unlinked(&self) -> bool {
        self.linked.is_none() && self.stack == ReviewStackNav::Unlinked
    }

    fn notice_once(&mut self, prefix: &'static str, line: String, cx: &mut Context<Self>) {
        if self.noticed.insert(prefix) {
            self.report_diagnostics(prefix, copy::REVIEW_DIAGNOSTICS, &[line], cx);
        }
    }

    fn settle_streamed_files(
        &mut self,
        outcome: shared_errors::Result<Option<String>>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(Some(head)) if self.model.head_oid().is_some_and(|shown| shown != head) => {
                if self.reloaded_head.as_ref() != Some(&head) {
                    self.reloaded_head = Some(head);
                    let line = copy::REVIEW_HEAD_MOVED_RELOADING.to_owned();
                    let summary = copy::REVIEW_DIAGNOSTICS;
                    self.report_diagnostics(REVIEW_DIAGNOSTICS_GROUP, summary, &[line], cx);
                    return self.refresh(cx);
                }
                let moved = Error::Validation { reason: copy::REVIEW_FILES_HEAD_MOVED.to_owned() };
                self.report(copy::REVIEW_FILES_FAILED, &moved, cx);
            }
            Ok(_) => self.complete_streamed_files(cx),
            Err(error) if files_failure_reportable(&error, self.model.file_count()) => {
                self.report(copy::REVIEW_FILES_FAILED, &error, cx);
            }
            Err(_) => {}
        }
        self.files_settled = true;
        self.load_dependencies(cx);
    }

    fn complete_streamed_files(&mut self, cx: &mut Context<Self>) {
        let loaded = self.model.file_count() as u64;
        if self.model.changed_file_total().is_some_and(|total| total > loaded) {
            self.model.mark_files_capped();
            self.complete_capped_files(cx);
        }
    }

    fn complete_capped_files(&mut self, cx: &mut Context<Self>) {
        let local = self
            .linked
            .as_ref()
            .map(|linked| linked.path.clone())
            .and_then(|path| self.model.take_local_inventory().map(|range| (path, range)));
        match local {
            Some((path, (base, head))) => self.load_local_files(path, base, head, cx),
            None if self.model.files_capped()
                && (self.linked.is_some() || self.repository_unlinked()) =>
            {
                self.notice_files_capped(cx)
            }
            None => {}
        }
    }

    fn notice_files_capped(&mut self, cx: &mut Context<Self>) {
        let loaded = self.model.file_count() as u64;
        let missing = match self.model.changed_file_total() {
            Some(total) if total <= loaded => return,
            total => total.map(|total| total - loaded),
        };
        let line = copy::review_files_capped(missing, GITHUB_REVIEW_FILES_PAGE_CEILING);
        self.notice_once(REVIEW_FILES_CAPPED_GROUP, line, cx);
    }

    fn load_local_files(
        &mut self,
        path: PathBuf,
        base: String,
        head: String,
        cx: &mut Context<Self>,
    ) {
        let generation = self.model.generation();
        let loading = self.runtime.review_files(path, base, head);
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_FILES,
            loading,
            cx,
            move |view, outcome, cx| {
                let from = view.model.file_count();
                match outcome.and_then(|files| view.model.append_local_files(generation, files)) {
                    Ok(true) => view.absorb_files(from, cx),
                    Ok(false) => {}
                    Err(error)
                        if view.model.admits(generation)
                            && view.model.pending_files_cursor().is_some() =>
                    {
                        tracing::warn!(%error, "{LOCAL_REVIEW_FILES_FALLBACK}");
                        view.stream_snapshot_files(generation, cx)
                    }
                    Err(error) => view.report(copy::REVIEW_FILES_FAILED, &error, cx),
                }
            },
        );
    }

    fn settle_linked_repository(&mut self, cx: &mut Context<Self>) {
        self.complete_capped_files(cx);
        self.load_local_diff(cx);
    }

    fn spawn_model_tracked<T: 'static>(
        &self,
        label: impl Into<Option<&'static str>>,
        generation: u64,
        work: impl std::future::Future<Output = shared_errors::Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, shared_errors::Result<T>, &mut Context<Self>) + 'static,
    ) {
        self.spawn_tracked(label, work, cx, move |view, outcome, cx| {
            if !view.model.admits(generation) {
                return;
            }
            apply(view, outcome, cx);
        });
    }

    fn load_linked_repository(&mut self, cx: &mut Context<Self>) {
        let generation = self.model.generation();
        let loading = self.runtime.review_repository_path(self.model.target().workspace_review());
        self.spawn_model_tracked(
            copy::JOB_LOADING_REVIEW_REPOSITORY,
            generation,
            loading,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok(Some(linked)) => {
                        let path = linked.path.clone();
                        if view.linked.as_ref().is_none_or(|current| current.path != path) {
                            view.reset_blame();
                        }
                        view.linked = Some(linked);
                        view.load_review_hotspots(path.clone(), cx);
                        view.load_review_stack(path.clone(), cx);
                        view.load_agent_runs(path.clone(), cx);
                        view.load_ownership_gaps(path, cx);
                        view.load_dependencies(cx);
                    }
                    Ok(None) => {
                        view.reset_blame();
                        view.linked = None;
                        view.stack = ReviewStackNav::Unlinked;
                        view.agent_runs.clear();
                        view.ownership.reset();
                    }
                    Err(error) => {
                        view.reset_blame();
                        view.linked = None;
                        view.stack = ReviewStackNav::Failed;
                        view.agent_runs.clear();
                        view.ownership.reset();
                        view.report(copy::REVIEW_REPOSITORY_LOAD_FAILED, &error, cx);
                    }
                }
                view.load_remaining_files(generation, cx);
                view.settle_linked_repository(cx);
            },
        );
    }

    fn load_review_stack(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let generation = self.model.generation();
        let loading = self.runtime.read_stack_listing(path);
        self.spawn_model_tracked(
            copy::JOB_LOADING_REVIEW_STACK,
            generation,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(listing) => {
                    view.stack = ReviewStackNav::from_stacks(
                        &listing.stacks,
                        view.model.target(),
                        &view.stack,
                    );
                    view.load_join_gate(cx);
                }
                Err(error) => {
                    view.stack = ReviewStackNav::Failed;
                    view.report(copy::REVIEW_STACK_LOAD_FAILED, &error, cx);
                }
            },
        );
    }

    fn load_agent_runs(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(head) = self.current_head() else {
            return;
        };
        let generation = self.model.generation();
        let loading = self.runtime.pull_request_runs(
            path,
            PullRequestRef::Head(head),
            self.agent_runs.stamp(),
        );
        self.spawn_tracked(copy::JOB_LOADING_REVIEW_RUNS, loading, cx, move |view, outcome, cx| {
            if !view.model.admits(generation) {
                return;
            }
            match outcome {
                Ok(None) => {}
                Ok(Some(found)) => {
                    if let Some(count) = view.agent_runs.settle(found) {
                        view.messages.update(cx, |messages, cx| {
                            let text = copy::review_runs_unreadable(count);
                            messages.push_severity(MessageSeverity::Warning, text, None, None, cx)
                        });
                    }
                }
                Err(error) => {
                    view.agent_runs.clear();
                    view.report(copy::REVIEW_RUNS_LOAD_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
    }

    fn load_join_gate(&self, cx: &mut Context<Self>) {
        let (Some(linked), Some(stack)) = (&self.linked, self.stack.awaited_gate()) else {
            return;
        };
        let generation = self.model.generation();
        let wanted = Some(stack.as_str().to_owned());
        let loading = self.runtime.read_stacks(linked.path.clone(), wanted);
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_STACK,
            loading,
            cx,
            move |view, outcome, cx| {
                if !view.model.admits(generation) {
                    return;
                }
                match outcome {
                    Ok(read) => view.stack.apply_gate(&stack, &read, view.model.target()),
                    Err(error) => view.report(copy::REVIEW_STACK_LOAD_FAILED, &error, cx),
                }
            },
        );
    }

    fn load_ownership_gaps(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let generation = self.ownership.begin();
        let (subscription, loading) =
            self.runtime.ownership_gaps(path.clone(), ownership_window_start());
        self.ownership_subscription = Some(subscription);
        self.spawn_tracked(copy::JOB_LOADING_OWNERSHIP, loading, cx, move |view, outcome, cx| {
            match view.ownership.apply(generation, outcome) {
                OwnershipEffect::Stale | OwnershipEffect::Settled | OwnershipEffect::Building => {}
                OwnershipEffect::Unavailable(reason) => view.messages.update(cx, |messages, cx| {
                    messages.report_ownership_unavailable(&path, reason, cx);
                }),
            }
        });
    }

    fn copy_to_clipboard(&self, text: String, announcement: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(MessageSeverity::Info, announcement, None, None, cx)
        });
    }

    fn copy_check_log(&mut self, cx: &mut Context<Self>) {
        let copied = self.check_detail.log().map_or_else(
            || {
                Err(Error::Validation {
                    reason: copy::REVIEW_CHECK_LOG_COPY_UNAVAILABLE.to_owned(),
                })
            },
            |log| log.copyable_text().map(|text| (text, log.truncated())),
        );
        match copied {
            Ok((text, truncated)) => {
                let announcement = if truncated {
                    copy::REVIEW_CHECK_LOG_COPIED_TRUNCATED
                } else {
                    copy::REVIEW_CHECK_LOG_COPIED
                };
                self.copy_to_clipboard(text, announcement.to_owned(), cx);
            }
            Err(error) => self.report(copy::REVIEW_CHECK_LOG_COPY_FAILED, &error, cx),
        }
    }

    fn load_review_hotspots(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let generation = self.model.generation();
        let loading = self.runtime.load_review_hotspots(path);
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_HOTSPOTS,
            loading,
            cx,
            move |view, outcome, cx| {
                if view.model.admits(generation)
                    && let Err(error) =
                        outcome.and_then(|hotspots| view.model.apply_hotspots(hotspots))
                {
                    view.report(copy::REVIEW_HOTSPOTS_LOAD_FAILED, &error, cx);
                }
            },
        );
    }

    fn load_comments(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_COMMENTS_FAILED, cx) else {
            self.model.fail_comments(generation);
            return;
        };
        let number = self.model.target().number;
        if self.model.threads_status() == ReviewThreadsStatus::Loading {
            let stored = self.runtime.stored_review_comments(repository.clone(), number);
            self.spawn_tracked(None, stored, cx, move |view, outcome, cx| {
                let applied = outcome
                    .and_then(|comments| view.model.apply_stored_comments(generation, &comments));
                if let Err(error) = applied {
                    view.report(copy::REVIEW_COMMENTS_FAILED, &error, cx);
                }
            });
        }
        let (pages, mut arrivals) = mpsc::unbounded_channel();
        let loading = self.runtime.provider_review_comments(repository, number, Some(pages));
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(comments) = arrivals.recv().await {
                let Some(view) = this.upgrade() else { break };
                view.update(cx, |view, cx| {
                    if let Err(error) = view.model.apply_comment_page(generation, &comments) {
                        view.report(copy::REVIEW_COMMENTS_FAILED, &error, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_COMMENTS,
            loading,
            cx,
            move |view, outcome, cx| match view.model.apply_comments(generation, outcome) {
                Ok(refusals) => refusals
                    .into_iter()
                    .for_each(|(summary, refusal)| view.report(summary, &refusal, cx)),
                Err(error) => view.report(copy::REVIEW_COMMENTS_FAILED, &error, cx),
            },
        );
    }

    fn load_stored_issues(&mut self, generation: u64, cx: &mut Context<Self>) {
        self.issue_read += 1;
        let read = self.issue_read;
        let loading = self.runtime.pull_request_issues(self.model.target().clone());
        self.spawn_model_tracked(
            copy::JOB_LOADING_REVIEW_ISSUES,
            generation,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(keys) => {
                    if view.issue_read == read && view.issue_writes_pending == 0 {
                        view.model.apply_stored_issues(keys);
                    }
                }
                Err(error) => view.report(copy::REVIEW_ISSUES_LOAD_FAILED, &error, cx),
            },
        );
    }

    fn load_issue_options(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            let error = Error::Validation { reason: copy::REVIEW_ISSUES_NOT_LINKED.to_owned() };
            self.report(copy::REVIEW_ISSUE_OPTIONS_LOAD_FAILED, &error, cx);
            return;
        };
        let generation = self.model.generation();
        let loading = self.runtime.issue_listing(path, IssueScope::default(), IssueCursor::new());
        self.spawn_model_tracked(
            copy::JOB_LOADING_REVIEW_ISSUE_OPTIONS,
            generation,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(listing) => {
                    if let Some(detail) = failure_detail(&listing.failures, &listing.connections) {
                        view.messages.update(cx, |messages, cx| {
                            messages.push(copy::REVIEW_ISSUE_OPTIONS_LOAD_FAILED, Some(detail), cx)
                        });
                    }
                    view.model.apply_issue_options(listing.issues);
                }
                Err(error) => view.report(copy::REVIEW_ISSUE_OPTIONS_LOAD_FAILED, &error, cx),
            },
        );
    }

    fn toggle_issue(&mut self, key: String, link: bool, cx: &mut Context<Self>) {
        let generation = self.model.generation();
        self.issue_writes_pending += 1;
        let saving = self.runtime.set_pull_request_issue(self.model.target().clone(), key, link);
        self.spawn_tracked(copy::JOB_SAVING_REVIEW_ISSUE, saving, cx, move |view, outcome, cx| {
            view.issue_writes_pending = view.issue_writes_pending.saturating_sub(1);
            if let Err(error) = outcome
                && view.model.admits(generation)
            {
                view.report(copy::REVIEW_ISSUE_SAVE_FAILED, &error, cx);
            }
            if view.issue_writes_pending == 0 {
                let current = view.model.generation();
                view.load_stored_issues(current, cx);
            }
        });
    }

    fn load_review_marks(&mut self, release_saving: bool, cx: &mut Context<Self>) {
        let generation = self.model.generation();
        let loading = self.runtime.review_marks_snapshot(self.model.target().workspace_review());
        self.spawn_tracked(Option::<&str>::None, loading, cx, move |view, outcome, cx| {
            if release_saving {
                view.saving_marks = false;
            }
            if view.model.admits(generation)
                && let Err(error) =
                    outcome.and_then(|snapshot| view.model.apply_marks_snapshot(snapshot))
            {
                view.report(copy::REVIEW_MARKS_LOAD_FAILED, &error, cx);
            }
        });
    }

    fn toggle_reviewed(&mut self, cx: &mut Context<Self>) {
        match self.model.selected_mark_request() {
            Ok((scope, changes)) => {
                let advance = (self.model.selected_reviewed() == Some(false))
                    .then_some(self.model.selected())
                    .flatten()
                    .map(Advance::File);
                self.save_marks(scope, changes, advance, cx);
            }
            Err(error) => self.report(copy::REVIEW_MARK_FAILED, &error, cx),
        }
    }

    fn toggle_card_reviewed(&mut self, unit: usize, cx: &mut Context<Self>) {
        let Some(constellation) = self.constellation.constellation() else {
            return;
        };
        let Some(node) = constellation.nodes().get(unit) else {
            return;
        };
        let marks = self.model.marks();
        let Some(scope) = marks.scope().cloned() else {
            return;
        };
        let marking = !marks.progress(&node.nodes).complete();
        let file_sections = |file_id: &str| -> Vec<ReviewNodeId> {
            constellation
                .nodes()
                .iter()
                .flat_map(|sibling| sibling.nodes.iter())
                .filter(|sibling| node_file(sibling) == file_id)
                .cloned()
                .collect()
        };
        let changes = marks.card_changes(&node.nodes, &file_sections);
        let advance =
            marking.then_some(Advance::Card { unit, from: self.constellation.selected() });
        self.save_marks(scope, changes, advance, cx);
    }

    fn save_marks(
        &mut self,
        scope: ReviewAnalysisScope,
        changes: Vec<MarkChange>,
        advance: Option<Advance>,
        cx: &mut Context<Self>,
    ) {
        if self.saving_marks {
            return;
        }
        self.saving_marks = true;
        let generation = self.model.generation();
        let saving =
            self.runtime.set_review_marks(self.model.target().workspace_review(), scope, changes);
        self.spawn_tracked(copy::JOB_SAVING_REVIEW_MARK, saving, cx, move |view, outcome, cx| {
            let mut reloading = false;
            if view.model.admits(generation) {
                match outcome.and_then(|marks| view.model.apply_mark_set(&marks)) {
                    Ok(()) => view.advance_after_mark(advance, cx),
                    Err(error) => {
                        view.report(copy::REVIEW_MARK_FAILED, &error, cx);
                        view.load_review_marks(true, cx);
                        reloading = true;
                    }
                }
            }
            view.saving_marks = reloading;
        });
    }

    fn advance_after_mark(&mut self, advance: Option<Advance>, cx: &mut Context<Self>) {
        match advance {
            Some(Advance::File(file)) if self.model.selected() == Some(file) => {
                if let Some(next) = self.model.next_unreviewed_file() {
                    self.select(next, cx);
                }
            }
            Some(Advance::Card { unit, from }) if self.constellation.selected() == from => {
                let marks = self.model.marks();
                self.constellation.advance_past(unit, |nodes| marks.progress(nodes).complete());
            }
            _ => {}
        }
    }

    fn current_head(&self) -> Option<String> {
        self.model.request().map(|request| request.head_oid.clone())
    }

    fn reconcile_constellation_head(&mut self, cx: &mut Context<Self>) {
        let head = self.current_head();
        match &self.constellation_head {
            Some(started) if Some(started) != head.as_ref() => self.start_constellation(cx),
            Some(_) => {}
            None => self.constellation_head = head,
        }
    }

    fn load_constellation(&mut self, cx: &mut Context<Self>) {
        if !self.constellation.loading() {
            self.start_constellation(cx);
        }
    }

    fn start_constellation(&mut self, cx: &mut Context<Self>) {
        self.constellation_head = self.current_head();
        self.constellation_generation += 1;
        let generation = self.constellation_generation;
        let clock = StartupClock::start();
        clock.emit(CONSTELLATION_LOAD_STARTED_EVENT);
        self.constellation_clock = Some(clock);
        self.constellation.begin_load();
        self.analysis = None;
        self.analysis_groups = ReviewGroups::default();
        let target = self.model.target();
        let (progress, updates) = watch::channel(None);
        let (pages, mut arrivals) = mpsc::unbounded_channel();
        let loading =
            self.runtime.review_analysis_pages(target.workspace_review(), progress, pages);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let job = jobs.update(cx, |jobs, cx| jobs.start(copy::JOB_LOADING_CONSTELLATION, cx));
        let settled = Rc::new(Cell::new(false));
        self.follow_analysis_progress(job, updates, Rc::clone(&settled), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(first) = arrivals.recv().await {
                let mut batch = vec![first];
                while let Ok(page) = arrivals.try_recv() {
                    batch.push(page);
                }
                let Some(view) = this.upgrade() else { break };
                let current = view.update(cx, |view, cx| {
                    let current = view.constellation_generation == generation;
                    if current {
                        view.constellation.receive(&batch);
                        if let Some(cards) = view
                            .constellation
                            .constellation()
                            .map(|c| c.nodes().len())
                            .filter(|cards| *cards > 0)
                            && let Some(clock) = view.constellation_clock.take()
                        {
                            clock.emit_cards(CONSTELLATION_FIRST_CARD_EVENT, cards);
                        }
                        batch.iter().for_each(|page| view.analysis_groups.absorb(page));
                        cx.notify();
                    }
                    current
                });
                if !current {
                    break;
                }
            }
            drop(arrivals);
            let outcome = loading.await;
            settled.set(true);
            let finished = match &outcome {
                Ok(_) => JobOutcome::Finished,
                Err(Error::ReviewAnalysisCancelled) => JobOutcome::Cancelled,
                Err(_) => JobOutcome::Failed,
            };
            settle(&jobs, &messages, job, finished, cx);
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.constellation_generation == generation {
                        match outcome {
                            Ok(manifest) => {
                                view.analysis = Some(ReviewIntent::from_manifest(
                                    &manifest,
                                    std::mem::take(&mut view.analysis_groups),
                                ));
                                view.constellation.finish_load();
                                view.load_review_marks(false, cx);
                            }
                            Err(error) => {
                                if requires_linked_repository(&error) {
                                    view.constellation.unlink_load();
                                } else {
                                    view.constellation.fail_load();
                                }
                                view.report(copy::CONSTELLATION_LOAD_FAILED, &error, cx);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn follow_analysis_progress(
        &mut self,
        job: u64,
        mut updates: watch::Receiver<Option<ReviewRepositoryProgress>>,
        settled: Rc<Cell<bool>>,
        cx: &mut Context<Self>,
    ) {
        let jobs = self.jobs.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut shown = None;
            while updates.changed().await.is_ok() {
                let latest = *updates.borrow_and_update();
                let Some(update) = latest else { continue };
                let (done, total) = match update {
                    ReviewRepositoryProgress {
                        stacks_done: Some(done),
                        stacks_total: Some(total),
                        ..
                    }
                    | ReviewRepositoryProgress {
                        files_done: Some(done),
                        files_total: Some(total),
                        ..
                    } => (done, Some(total)),
                    _ => (0, None),
                };
                let label = copy::constellation_job_label(update.phase, update.stage);
                let reported = jobs.update(cx, |jobs, cx| {
                    if settled.get() {
                        return Ok(());
                    }
                    if shown != Some(label) {
                        jobs.revise(job, label, Vec::new(), cx)?;
                    }
                    jobs.report(job, done, total, cx)
                });
                shown = Some(label);
                if let Err(error) = reported {
                    deliver_from_task(&messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
                    return;
                }
            }
        })
        .detach();
    }

    pub fn accepts(&self, action: &ReviewAction) -> bool {
        let canvas_only =
            matches!(action, ReviewAction::ToggleNode | ReviewAction::Zoom(_) | ReviewAction::Fit);
        let log_only = matches!(
            action,
            ReviewAction::NextCheckLogError
                | ReviewAction::PreviousCheckLogError
                | ReviewAction::ToggleCheckLogWrap
                | ReviewAction::OpenCheckLogFind
                | ReviewAction::RerunCheckJob(_)
                | ReviewAction::ConfirmRerunCheckJob
                | ReviewAction::CancelRerunCheckJob
        );
        let permitted = match &self.check_detail.0 {
            Some((_, log)) => log.is_some() && log_only,
            None => !log_only && (self.mode == ReviewMode::Constellation || !canvas_only),
        };
        let merge_bar_hidden = matches!(action, ReviewAction::Merge | ReviewAction::AutoMerge)
            && (self.mode != ReviewMode::Files || self.model.side_tab() != ReviewSideTab::Overview);
        let loaded_only = matches!(
            action,
            ReviewAction::OpenConversationComment
                | ReviewAction::SetVerdictMenu(true)
                | ReviewAction::Merge
                | ReviewAction::AutoMerge
        );
        let rerun_dismissal = matches!(action, ReviewAction::CancelRerunCheckJob);
        self.thread_compose.is_none()
            && (!self.drafts.editing() || (rerun_dismissal && self.drafts.composer().is_none()))
            && self.model.form().verdict().is_none()
            && permitted
            && !merge_bar_hidden
            && (!loaded_only || self.model.availability() == ReviewAvailability::Ready)
    }

    fn set_mode(&mut self, mode: ReviewMode, cx: &mut Context<Self>) {
        if mode == self.mode || self.draft_saving() {
            return;
        }
        self.discard_draft_composer(cx);
        self.dismiss_ticket(cx);
        self.mode = mode;
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.draft_saving() {
            return;
        }
        self.load(cx);
        self.load_constellation(cx);
        self.probe_preview_runtime(cx);
        if self.ci.take().is_some() {
            self.load_ci(cx);
        }
    }

    fn step_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        match self.mode {
            ReviewMode::Files => self.step(delta, cx),
            ReviewMode::Constellation => self.constellation.step(delta),
        }
    }

    fn canvas_action(&mut self, action: CanvasAction, cx: &mut Context<Self>) {
        if matches!(
            action,
            CanvasAction::Wheel { .. }
                | CanvasAction::Pinch { .. }
                | CanvasAction::Zoom { .. }
                | CanvasAction::DragBegin(_)
                | CanvasAction::Jump(_)
                | CanvasAction::Fit
                | CanvasAction::FitWidth
                | CanvasAction::Step(_)
        ) {
            self.dismiss_ticket(cx);
        }
        match action {
            CanvasAction::Wheel { delta_x, delta_y } => self.constellation.pan((delta_x, delta_y)),
            CanvasAction::Pinch { delta, at, phase } => self.constellation.pinch(delta, at, phase),
            CanvasAction::Zoom { direction, at } => self.constellation.zoom_step(direction, at),
            CanvasAction::DragBegin(point) => self.constellation.begin_drag(point),
            CanvasAction::DragMove(point) => self.constellation.drag_to(point),
            CanvasAction::DragEnd => self.constellation.end_drag(),
            CanvasAction::Jump(world) => self.constellation.jump_to(world),
            CanvasAction::Fit => self.constellation.fit(),
            CanvasAction::FitWidth => self.constellation.fit_width(),
            CanvasAction::Analyse => self.load_constellation(cx),
            CanvasAction::OpenRepository => cx.emit(ReviewEvent::OpenRepository),
            CanvasAction::Step(delta) => self.constellation.step(delta),
            CanvasAction::ToggleFold(unit) => self.constellation.toggle_fold(unit),
            CanvasAction::ToggleHunk(unit) => self.constellation.toggle_hunk(unit),
            CanvasAction::ToggleReviewed(unit) => self.toggle_card_reviewed(unit, cx),
            CanvasAction::ToggleReviewedFold(unit) => self.constellation.toggle_reviewed_fold(unit),
            CanvasAction::Thread(intent) => self.thread_intent(intent, cx),
            CanvasAction::RevealNotes(unit) => self.constellation.reveal_notes(unit),
            CanvasAction::Range(gesture) => self.card_range_gesture(gesture, cx),
            CanvasAction::Resize { unit, edge, at } => {
                self.constellation.begin_resize(unit, edge, at)
            }
            CanvasAction::ResetSize(unit) => self.constellation.reset_card_size(unit),
            CanvasAction::OpenFile(unit) => self.open_unit_file(unit, cx),
            CanvasAction::Delete => {}
        }
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(verdict) = self.model.form().verdict() else {
            return self.report(
                copy::REVIEW_SUBMIT_FAILED,
                &refused(copy::REVIEW_VERDICT_REQUIRED),
                cx,
            );
        };
        let Some(repository) = self.repository(copy::REVIEW_SUBMIT_FAILED, cx) else {
            return;
        };
        let synced_repository = repository.clone();
        let request = match self.model.begin_submit(repository) {
            Ok(request) => request,
            Err(error) => return self.report(copy::REVIEW_SUBMIT_FAILED, &error, cx),
        };
        let unsent = UnsentReview { verdict, body: request.body.clone() };
        match self.drafts.begin_submit(&request, verdict) {
            SubmitRoute::Draft(plan) => {
                let submitting = self.runtime.submit_review_draft(*plan);
                self.track_submission(submitting, verdict, Some(unsent), cx);
            }
            SubmitRoute::Plain => self.queue_review(request, synced_repository, unsent, cx),
            SubmitRoute::Refused(reason) => {
                self.restore_review(unsent);
                let error = Error::Validation { reason: reason.to_owned() };
                self.report(copy::REVIEW_SUBMIT_FAILED, &error, cx);
            }
        }
        cx.emit(ReviewEvent::OfflineStateChanged);
    }

    fn queue_review(
        &mut self,
        request: ProviderReviewSubmit,
        repository: ProviderRepository,
        unsent: UnsentReview,
        cx: &mut Context<Self>,
    ) {
        let number = request.number;
        let verdict = unsent.verdict;
        let queueing = self.runtime.queue_provider_review(request);
        let runtime = self.runtime.clone();
        self.spawn_tracked(None, queueing, cx, move |view, outcome, cx| match outcome {
            Ok(pull_request_id) => {
                cx.emit(ReviewEvent::OfflineStateChanged);
                let replaying =
                    runtime.replay_pull_request_outbox(repository.clone(), pull_request_id, number);
                let confirmed =
                    Box::pin(async move { replaying.await.and_then(replay_held).map(|()| true) });
                view.track_submission(confirmed, verdict, None, cx);
            }
            Err(error) => {
                view.drafts.finish_operation();
                view.restore_review(unsent);
                view.report(copy::REVIEW_SUBMIT_FAILED, &error, cx);
                cx.emit(ReviewEvent::OfflineStateChanged);
            }
        });
    }

    fn track_submission(
        &mut self,
        submitting: RuntimeFuture<bool>,
        verdict: ReviewVerdict,
        unsent: Option<UnsentReview>,
        cx: &mut Context<Self>,
    ) {
        self.spawn_tracked(
            copy::JOB_SUBMITTING_REVIEW,
            submitting,
            cx,
            move |view, outcome, cx| {
                let outcome = outcome.and_then(|confirmed| {
                    if confirmed {
                        Ok(())
                    } else {
                        Err(Error::Validation {
                            reason: copy::REVIEW_SUBMIT_UNCONFIRMED.to_owned(),
                        })
                    }
                });
                view.drafts.finish_operation();
                match outcome {
                    Ok(()) => {
                        cx.emit(ReviewEvent::Submitted {
                            target: view.model.target().clone(),
                            verdict,
                        });
                    }
                    Err(error) => {
                        if let Some(unsent) = unsent {
                            view.restore_review(unsent);
                        }
                        view.report(copy::REVIEW_SUBMIT_FAILED, &error, cx);
                        view.reload_drafts_if_pending(cx);
                        cx.emit(ReviewEvent::OfflineStateChanged);
                    }
                }
            },
        );
    }

    fn restore_review(&mut self, unsent: UnsentReview) {
        let form = self.model.form_mut();
        form.open(unsent.verdict);
        form.set_body(unsent.body);
    }

    fn submit_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.key != KEY_ESCAPE
            || (self.thread_compose.is_none()
                && self.drafts.dialog_composer().is_some_and(DraftComposer::saving))
        {
            return;
        }
        if self.thread_compose.is_some() {
            self.cancel_thread_compose();
        } else {
            self.model.form_mut().close();
        }
        cx.notify();
    }

    fn type_body(&mut self, body: String) {
        if let Some(compose) = self.thread_compose.as_mut() {
            compose.set_body(body);
        } else if let Some(composer) = self.drafts.composer_mut() {
            if !composer.saving() {
                composer.set_body(body);
            }
        } else {
            self.model.form_mut().set_body(body);
        }
    }

    fn insert_suggestion(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.drafts.diff_composer().map(|composer| composer.target().clone())
        else {
            return;
        };
        let lines = (target.side == DiffSide::New)
            .then(|| self.model.diff().new_side_lines(&target.path, target.first, target.line))
            .flatten();
        match (lines, self.drafts.composer_mut()) {
            (Some(lines), Some(composer)) => composer.append_suggestion(&lines),
            _ => {
                let error = Error::Validation {
                    reason: copy::REVIEW_DRAFT_SUGGESTION_UNAVAILABLE.to_owned(),
                };
                self.report(copy::SUGGESTION_AUTHOR_FAILED, &error, cx);
            }
        }
    }

    fn snapshot_priority(&self) -> SnapshotPriority {
        SnapshotPriority {
            selected: self.model.selected_file().map(|file| file.path.clone()),
            group: self
                .analysis
                .iter()
                .flat_map(|analysis| analysis.selected_paths())
                .map(str::to_owned)
                .collect(),
        }
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.model.selected() == Some(index) || self.draft_saving() {
            return;
        }
        self.discard_draft_composer(cx);
        self.dismiss_ticket(cx);
        self.pending_jump = None;
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        match self.model.select(index) {
            Ok(_) => self.load_local_diff(cx),
            Err(error) => self.report(copy::REVIEW_DIFF_FAILED, &error, cx),
        }
        self.follow_selection(cx);
    }

    fn follow_selection(&mut self, cx: &mut Context<Self>) {
        self.share_reviewed_files(cx);
        if let Some(key) = &self.snapshot_key
            && let Err(error) = self.runtime.update_review_priority(key, self.snapshot_priority())
        {
            self.report(copy::REVIEW_DIFF_FAILED, &error, cx);
        }
        self.dependency_card.dismiss();
        self.focus_dependency_tokens();
        self.sync_blame(cx);
    }

    fn focus_dependency_tokens(&mut self) {
        if let Some(path) = self.model.selected_file().map(|file| file.path.clone()) {
            self.dependencies.focus_tokens(&path);
        }
    }

    fn load_dependencies(&mut self, cx: &mut Context<Self>) {
        if !self.files_settled {
            return;
        }
        let (Some(linked), Some(request)) = (self.linked.as_ref(), self.model.request()) else {
            return;
        };
        let path = linked.path.clone();
        let head = request.head_oid.clone();
        let bases: Vec<String> = request.base_oid.iter().cloned().collect();
        self.dependencies.set_commit(&head, &bases);
        let Some(load) = self.dependencies.begin(&self.model.file_paths()) else {
            return;
        };
        let generation = load.generation;
        let reading = self.runtime.dependency_summary(path, load.head, load.paths);
        self.spawn_tracked(
            copy::JOB_LOADING_DEPENDENCIES,
            reading,
            cx,
            move |view, outcome, cx| {
                match view.dependencies.settle(generation, outcome) {
                    DependencySettled::Applied(reasons) => {
                        view.focus_dependency_tokens();
                        view.load_token_releases(cx);
                        if let Some(reasons) = reasons {
                            view.report_diagnostics(
                                REVIEW_DEPENDENCIES_GROUP,
                                copy::DEPENDENCY_FAILED,
                                &reasons,
                                cx,
                            );
                        }
                    }
                    DependencySettled::Failed(error) => {
                        view.report(copy::DEPENDENCY_FAILED, &error, cx)
                    }
                    DependencySettled::Quiet => {}
                }
                cx.notify();
            },
        );
    }

    fn load_token_releases(&mut self, cx: &mut Context<Self>) {
        if let (Some(linked), Some(load)) =
            (self.linked.as_ref(), self.dependencies.begin_token_releases())
        {
            let env = (&self.jobs, &self.messages, &self.runtime);
            spawn_token_releases(
                env,
                &linked.path,
                load,
                |view: &mut Self| &mut view.dependencies,
                cx,
            );
        }
    }

    fn toggle_blame(&mut self, cx: &mut Context<Self>) {
        let target = self.model.blame_target();
        self.flip_blame(target, cx);
    }

    fn sync_blame(&mut self, cx: &mut Context<Self>) {
        let target = self.model.blame_target();
        self.reload_blame(target, cx);
    }

    fn dismiss_dependency_card(&mut self) {
        self.dependency_card.dismiss();
        self.dependencies.clear_token_hover();
    }

    fn dependency_card_host(&self, cx: &mut Context<Self>) -> Option<Deferred> {
        let key = self.dependency_card.open()?.to_owned();
        let card = self.dependencies.token_card(&key)?;
        Some(dependency_card_host(
            &self.dependency_card,
            (key, card),
            |view: &mut Self| &mut view.dependency_card,
            Self::dismiss_dependency_card,
            None,
            |_, cx| cx.notify(),
            cx,
        ))
    }

    fn load_local_diff(&mut self, cx: &mut Context<Self>) {
        let linked = self.linked.as_ref().map(|linked| linked.path.clone());
        let Some((base, head, file, previous)) = self.model.local_diff_request() else {
            if let Some(path) = linked {
                self.load_sources(path, cx);
            }
            return;
        };
        let Some(path) = linked else {
            if self.repository_unlinked() && !self.model.shows_drawing_text() {
                let line = copy::REVIEW_IMAGE_UNLINKED.to_owned();
                self.notice_once(REVIEW_IMAGE_UNLINKED_GROUP, line, cx);
            }
            return;
        };
        let generation = self.model.diff().generation();
        let loading = self.runtime.review_file_diff(path.clone(), base, head, file, previous);
        self.spawn_tracked(copy::JOB_LOADING_REVIEW_DIFF, loading, cx, move |view, outcome, cx| {
            match view.model.apply_local_diff(generation, outcome) {
                Ok(DiffEffect::Applied) => {
                    view.apply_pending_jump();
                    let renderer = cx.svg_renderer();
                    let wanted = view.model.diff().wanted();
                    let loads = view
                        .model
                        .diff()
                        .pending_images()
                        .into_iter()
                        .map(|image| {
                            let (path, renderer) = (path.clone(), renderer.clone());
                            let wanted = wanted.clone();
                            let loading =
                                view.runtime.image_blob(path, image.clone(), wanted, renderer);
                            (image, loading)
                        })
                        .collect();
                    load_diff_images(
                        &view.jobs,
                        &view.messages,
                        generation,
                        loads,
                        |view: &mut Self| view.model.diff_mut(),
                        cx,
                    );
                    let uasset_loads = view
                        .model
                        .diff()
                        .pending_uassets()
                        .into_iter()
                        .map(|(key, source)| {
                            (key, view.runtime.uasset_summary(path.clone(), source))
                        })
                        .collect();
                    load_diff_uassets(
                        &view.jobs,
                        &view.messages,
                        generation,
                        uasset_loads,
                        |view: &mut Self| view.model.diff_mut(),
                        cx,
                    );
                    view.load_sources(path, cx);
                }
                Ok(DiffEffect::Failed(detail)) => view.messages.update(cx, |messages, cx| {
                    messages.push(copy::REVIEW_DIFF_FAILED, Some(detail), cx)
                }),
                Ok(_) => {}
                Err(error) => view.report(copy::REVIEW_DIFF_FAILED, &error, cx),
            }
        });
    }

    fn reload_lfs_image(
        &mut self,
        oid: &str,
        generation: u64,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let renderer = cx.svg_renderer();
        let wanted = self.model.diff().wanted();
        let matches: Vec<PictureId> = self
            .model
            .diff()
            .pending_images()
            .into_iter()
            .filter(|picture| picture.oid == oid)
            .collect();
        for picture in &matches {
            self.model.diff_mut().reset_image(picture);
        }
        let loads = matches
            .into_iter()
            .map(|picture| {
                let (path, renderer) = (path.clone(), renderer.clone());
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
            |view: &mut Self| view.model.diff_mut(),
            cx,
        );
    }

    fn reload_lfs_uasset(
        &mut self,
        oid: &str,
        generation: u64,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let found = self
            .model
            .diff()
            .pending_uassets()
            .into_iter()
            .find(|(_, blob)| blob.oid.as_deref() == Some(oid));
        let Some((key, source)) = found else {
            return;
        };
        self.model.diff_mut().reset_uasset(&key);
        let loading = self.runtime.uasset_summary(path, source);
        load_diff_uassets(
            &self.jobs,
            &self.messages,
            generation,
            vec![(key, loading)],
            |view: &mut Self| view.model.diff_mut(),
            cx,
        );
    }

    fn apply_lfs_download(
        &mut self,
        oid: &str,
        preview: LfsPreviewUse,
        size: u64,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let generation = self.model.diff().generation();
        match preview {
            LfsPreviewUse::Image => self.reload_lfs_image(oid, generation, path, cx),
            LfsPreviewUse::Uasset => self.reload_lfs_uasset(oid, generation, path, cx),
            LfsPreviewUse::Text => {
                if self.model.diff_mut().mark_lfs_found(oid, size) {
                    self.load_local_diff(cx);
                }
            }
        }
    }

    fn start_lfs_download(&mut self, target: LfsDownloadTarget, cx: &mut Context<Self>) {
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            return;
        };
        if self.model.diff().is_downloading_lfs(&target.oid) {
            return;
        }
        self.model.diff_mut().set_downloading_lfs(target.oid.clone(), true);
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
        let loading = self.runtime.download_lfs_object(path.clone(), request, cancelled);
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
                view.model.diff_mut().set_downloading_lfs(oid.clone(), false);
                match outcome {
                    Ok(result) => view.apply_lfs_download(&oid, preview, result.size, path, cx),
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

    fn load_sources(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let requests = self.model.diff_mut().source_requests();
        if requests.is_empty() {
            return;
        }
        let loading = self.runtime.diff_sources(path, requests);
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        cx.spawn(async move |this, cx| {
            let label = copy::JOB_LOADING_HIGHLIGHTING;
            let outcome =
                track_routine(&jobs, &messages, label, loading, |_| JobOutcome::Finished, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if let DiffEffect::Failed(detail) = view.model.diff_mut().apply_sources(outcome)
                    {
                        messages.update(cx, |messages, cx| {
                            messages.push(copy::HIGHLIGHT_SOURCE_FAILED, Some(detail), cx)
                        });
                    }
                    view.model.recolor_threads();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(index) = self.model.file_step(delta) {
            self.select(index, cx);
        }
    }

    fn step_hunk(&mut self, forward: bool, cx: &mut Context<Self>) {
        step_hunk(self.model.diff(), &self.scroll, forward);
        cx.notify();
    }

    fn reveal_thread_card(&mut self, index: usize) {
        let Some((path, line)) = self
            .model
            .threads()
            .get(index)
            .and_then(|thread| Some((thread.path.clone()?, i64::try_from(thread.line?).ok()?)))
        else {
            return;
        };
        let card = self
            .constellation
            .constellation()
            .and_then(|constellation| constellation.card_of_line(&path, line));
        if let Some(unit) = card {
            self.constellation.reveal_notes(unit);
        }
    }

    fn show_thread_in_side_pane(&mut self, index: usize) {
        self.model.set_side_tab(ReviewSideTab::Threads);
        if let Some(slot) =
            thread_slot(self.model.threads(), index, self.model.pending_review().is_some())
        {
            if self.side_list.item_count() <= slot {
                resize_list(&self.side_list, slot + 1, theme::REVIEW_THREAD_MIN_HEIGHT_PX);
            }
            self.side_list.scroll_to(ListOffset { item_ix: slot, offset_in_item: px(0.0) });
        }
    }

    fn step_thread(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(index) = self.model.adjacent_unresolved(forward) {
            self.reveal_thread(index, cx);
        }
        cx.notify();
    }

    fn reveal_thread(&mut self, index: usize, cx: &mut Context<Self>) {
        let waiting = matches!(self.pending_jump.take(), Some(PendingJump::Thread(_)));
        if self.mode == ReviewMode::Constellation {
            self.reveal_thread_card(index);
        }
        if self.draft_saving() {
            return;
        }
        if self
            .model
            .threads()
            .get(index)
            .and_then(|thread| thread.path.as_deref())
            .is_some_and(|path| self.model.selected_file().is_none_or(|file| file.path != path))
        {
            self.discard_draft_composer(cx);
        }
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        let selected = self.model.selected();
        match self.model.reveal_thread(index) {
            Ok(row) => {
                if let Some(row) = row {
                    let heights = self.model.diff().row_heights(flow_width_px(&self.scroll));
                    jump_to_row(&self.scroll, &heights, row);
                }
                let moved = self.model.selected() != selected;
                if moved {
                    self.dismiss_ticket(cx);
                    self.load_local_diff(cx);
                    self.follow_selection(cx);
                }
                if (moved || waiting) && self.model.local_diff_request().is_some() {
                    self.pending_jump =
                        self.model.threads().get(index).cloned().map(PendingJump::Thread);
                }
                self.show_thread_in_side_pane(index);
            }
            Err(error) => self.report(copy::REVIEW_THREAD_REVEAL_FAILED, &error, cx),
        }
    }

    fn thread_intent(&mut self, intent: ThreadIntent, cx: &mut Context<Self>) {
        match intent {
            ThreadIntent::Toggle(id) => self.model.diff_mut().toggle_thread(id),
            ThreadIntent::ShowFull(id) => {
                self.model.diff_mut().expand_thread(id);
                self.show_thread_in_side_pane(id);
            }
            ThreadIntent::Expand(at) => {
                self.model.diff_mut().toggle_minimized(at.thread, at.comment)
            }
            ThreadIntent::Ask(at, kind) => self
                .model
                .diff_mut()
                .ask_comment(at.thread, CommentPrompt { comment: at.comment, kind }),
            ThreadIntent::Dismiss => self.model.diff_mut().dismiss_prompt(),
            ThreadIntent::Reply(thread) => {
                let target = self.model.reply_target(thread);
                self.open_thread_compose(target.map(|kind| (kind, String::new())), cx);
            }
            ThreadIntent::Edit(at) => {
                let target = self.model.edit_target(at);
                self.open_thread_compose(target, cx);
            }
            ThreadIntent::DismissReview(at) => {
                let target = self.model.dismiss_target(at);
                self.open_thread_compose(target.map(|kind| (kind, String::new())), cx);
            }
            ThreadIntent::ApplySuggestion(at) => self.apply_suggestion(at, cx),
            ThreadIntent::Resolve(thread) => self.write_thread(ThreadWrite::Resolve { thread }, cx),
            ThreadIntent::React(at, reaction) => {
                self.model.diff_mut().dismiss_prompt();
                self.write_thread(ThreadWrite::React(at, reaction), cx)
            }
            ThreadIntent::Delete(at) => self.write_thread(ThreadWrite::Delete(at), cx),
            ThreadIntent::Minimize(at, classifier) => {
                self.write_thread(ThreadWrite::Minimize(at, classifier), cx)
            }
            ThreadIntent::SendToAgent(at) => self.bridge_comment_to_agent(at, cx),
        }
        cx.notify();
    }

    fn open_in_files(&mut self, path: &str, line: Option<u32>, cx: &mut Context<Self>) {
        let Some(index) = self.model.file_index(path) else {
            let error = Error::Validation { reason: copy::review_thread_file_missing(path) };
            return self.report(copy::REVIEW_DIFF_FAILED, &error, cx);
        };
        self.set_mode(ReviewMode::Files, cx);
        self.select(index, cx);
        self.pending_jump = line.map(|line| PendingJump::Line(path.to_owned(), line));
        self.apply_pending_jump();
        cx.notify();
    }

    fn apply_pending_jump(&mut self) {
        let row = match &self.pending_jump {
            Some(PendingJump::Line(path, line)) => {
                self.model.diff_mut().reveal_new_line(path, *line)
            }
            Some(PendingJump::Thread(thread)) => {
                let index = self.model.threads().iter().position(|known| known.same_thread(thread));
                index.and_then(|index| self.model.diff().thread_row(index))
            }
            None => return,
        };
        if let Some(row) = row {
            let heights = self.model.diff().row_heights(flow_width_px(&self.scroll));
            jump_to_row(&self.scroll, &heights, row);
            self.pending_jump = None;
        }
    }

    fn open_unit_file(&mut self, unit: usize, cx: &mut Context<Self>) {
        let target = self
            .constellation
            .constellation()
            .and_then(|constellation| constellation.nodes().get(unit))
            .map(|node| (node.path.clone(), node.lines.map(|(first, _)| first)));
        if let Some((path, line)) = target {
            self.open_in_files(&path, line, cx);
        }
    }

    fn scope_tree(&mut self, scope: Option<HashSet<String>>, cx: &mut Context<Self>) {
        if let Err(error) = self.model.set_scope(scope) {
            self.report(copy::REVIEW_DIFF_FAILED, &error, cx);
        }
        self.tree_scroll.set_offset(point(px(0.0), px(0.0)));
    }

    fn apply_suggestion(&mut self, at: CommentRef, cx: &mut Context<Self>) {
        let Some(checkout) = self.drafts.checkout_path().map(PathBuf::from) else {
            let error = Error::Validation { reason: copy::SUGGESTION_APPLY_UNLINKED.to_owned() };
            self.report(copy::SUGGESTION_APPLY_FAILED, &error, cx);
            return;
        };
        let request = match self.model.suggestion_request(at, self.current_head()) {
            Ok(request) => request,
            Err(error) => {
                self.report(copy::SUGGESTION_APPLY_FAILED, &error, cx);
                return;
            }
        };
        let applying = self.runtime.apply_suggestion(checkout, request);
        self.spawn_tracked(copy::JOB_APPLYING_SUGGESTION, applying, cx, |view, outcome, cx| {
            if let Err(error) = outcome {
                view.report(copy::SUGGESTION_APPLY_FAILED, &error, cx);
            }
            cx.notify();
        });
    }

    fn open_thread_compose(
        &mut self,
        target: shared_errors::Result<(ThreadComposeKind, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.thread_compose.as_ref().is_some_and(ThreadCompose::saving) {
            return;
        }
        match target {
            Ok((kind, body)) => self.thread_compose = Some(ThreadCompose::new(kind, body)),
            Err(error) => self.report(copy::THREAD_WRITE_FAILED, &error, cx),
        }
    }

    fn comment_now(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = self.drafts.diff_composer() else {
            return;
        };
        if composer.saving() || composer.block().is_some() {
            return;
        }
        if self.thread_compose.is_some() {
            let error = Error::Validation { reason: copy::THREAD_COMPOSE_OPEN.to_owned() };
            self.report(copy::THREAD_WRITE_FAILED, &error, cx);
            return;
        }
        let mut compose = ThreadCompose::new(composer.thread_kind(), composer.body().to_owned());
        self.cancel_draft_composer(cx);
        compose.begin_saving();
        let write = compose.write();
        self.thread_compose = Some(compose);
        self.write_thread(write, cx);
    }

    fn submit_thread_compose(&mut self, cx: &mut Context<Self>) {
        let Some(compose) = self.thread_compose.as_mut() else {
            return;
        };
        if compose.saving() || compose.block().is_some() {
            return;
        }
        let write = compose.write();
        compose.begin_saving();
        self.write_thread(write, cx);
    }

    fn write_thread(&mut self, write: ThreadWrite, cx: &mut Context<Self>) {
        let owns_compose = write.is_compose();
        let key = match self.model.write_key(&write) {
            Ok(key) => key,
            Err(error) => {
                self.finish_thread_write(None, owns_compose, false);
                self.report(copy::THREAD_WRITE_FAILED, &error, cx);
                return;
            }
        };
        let Some(repository) = self.repository(copy::THREAD_WRITE_FAILED, cx) else {
            self.finish_thread_write(None, owns_compose, false);
            return;
        };
        if key.as_ref().is_some_and(|key| self.threads_writing.contains(key)) {
            self.finish_thread_write(None, owns_compose, false);
            let error = Error::Validation { reason: copy::THREAD_WRITE_BUSY.to_owned() };
            self.report(copy::THREAD_WRITE_FAILED, &error, cx);
            return;
        }
        let request = match self.model.comment_write(&write, repository, self.current_head()) {
            Ok(request) => request,
            Err(error) => {
                self.finish_thread_write(None, owns_compose, false);
                self.report(copy::THREAD_WRITE_FAILED, &error, cx);
                return;
            }
        };
        self.model.diff_mut().dismiss_prompt();
        self.threads_writing.extend(key.clone());
        let writing = self.runtime.write_provider_review_comment(request);
        self.spawn_tracked(
            copy::JOB_WRITING_REVIEW_COMMENT,
            writing,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok(receipt) if receipt.confirmed => {
                        view.finish_thread_write(key.clone(), owns_compose, true);
                        let generation = view.model.generation();
                        view.load_comments(generation, cx);
                    }
                    Ok(_) => {
                        view.finish_thread_write(key.clone(), owns_compose, false);
                        let error =
                            Error::Validation { reason: copy::THREAD_WRITE_UNCONFIRMED.to_owned() };
                        view.report(copy::THREAD_WRITE_FAILED, &error, cx);
                    }
                    Err(error) => {
                        view.finish_thread_write(key.clone(), owns_compose, false);
                        view.report(copy::THREAD_WRITE_FAILED, &error, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    fn bridge_comment_to_agent(&mut self, at: CommentRef, cx: &mut Context<Self>) {
        let (review_ref, comment_id, body) = match self.model.agent_bridge_fields(at) {
            Ok(fields) => fields,
            Err(error) => return self.report(copy::REVIEW_AGENT_BRIDGE_FAILED, &error, cx),
        };
        let bridging = self.runtime.bridge_review_comment(review_ref, comment_id, body);
        self.spawn_tracked(
            copy::JOB_BRIDGING_REVIEW_COMMENT,
            bridging,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(_) => view.messages.update(cx, |messages, cx| {
                    messages.push_severity(
                        MessageSeverity::Info,
                        copy::REVIEW_AGENT_BRIDGE_SENT,
                        None,
                        None,
                        cx,
                    )
                }),
                Err(error) => view.report(copy::REVIEW_AGENT_BRIDGE_FAILED, &error, cx),
            },
        );
    }

    fn cancel_thread_compose(&mut self) {
        if self.thread_compose.as_ref().is_some_and(|compose| !compose.saving()) {
            self.thread_compose = None;
        }
    }

    fn finish_thread_write(&mut self, key: Option<WriteKey>, owns_compose: bool, confirmed: bool) {
        if let Some(key) = key {
            self.threads_writing.remove(&key);
        }
        if !owns_compose {
            return;
        }
        if confirmed {
            self.thread_compose = None;
        } else if let Some(compose) = self.thread_compose.as_mut() {
            compose.end_saving();
        }
    }

    fn load_ci(&mut self, cx: &mut Context<Self>) {
        if self.ci.is_some() {
            return;
        }
        self.ci = Some(CiInsightsBody::Loading);
        self.ci_generation += 1;
        let generation = self.ci_generation;
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED, cx) else {
            self.ci = None;
            return;
        };
        let loading = self.runtime.repository_ci_insights(repository, self.model.target().number);
        spawn_ci_insights(
            self.jobs.clone(),
            self.messages.clone(),
            loading,
            cx,
            move |view, outcome, cx| {
                if view.ci_generation != generation {
                    return;
                }
                match outcome {
                    Ok(body) => view.ci = Some(body),
                    Err(error) => {
                        view.ci = None;
                        view.report(copy::REPO_PR_CI_FAILED, &error, cx);
                    }
                }
            },
        );
    }

    fn refresh_check_detail(&mut self, cx: &mut Context<Self>) {
        let open = self.check_detail.0.as_ref();
        let Some(job_id) = open.and_then(|(check, _)| check.job_id.as_deref()) else {
            return;
        };
        let Some(check) = self.model.check_by_job(job_id).cloned() else {
            self.handle(ReviewAction::CloseCheckLog, cx);
            let error = Error::Validation { reason: copy::REVIEW_CHECK_INVALID.to_owned() };
            self.report(copy::REVIEW_CHECK_LOG_FAILED, &error, cx);
            return;
        };
        if let Some((open, log)) = &mut self.check_detail.0 {
            if check.log_job().is_none() {
                self.check_log_generation += 1;
                *log = None;
            }
            *open = check;
        }
    }

    fn open_check(&mut self, job_id: &str, jump: CheckJump, cx: &mut Context<Self>) {
        let Some(check) = self.model.check_by_job(job_id).cloned() else {
            self.check_jump = CheckJump::AtTop;
            let error = Error::Validation { reason: copy::REVIEW_CHECK_INVALID.to_owned() };
            self.report(copy::REVIEW_CHECK_LOG_FAILED, &error, cx);
            return;
        };
        self.show_check(check, jump, cx);
    }

    fn show_check(&mut self, check: ReviewCheck, jump: CheckJump, cx: &mut Context<Self>) {
        let log = check
            .log_job()
            .map(|job_id| CheckLog::new(job_id.to_owned(), self.model.check_running(job_id)));
        let loads = log.is_some();
        self.check_log_generation += 1;
        self.check_detail = CheckDetail(Some((check, log)));
        self.check_jump = jump;
        self.check_log_ticks = 0;
        self.check_log_scroll.set_offset(point(px(0.0), px(0.0)));
        self.check_log_focus_pending = true;
        if loads {
            self.reload_check_log(None, cx);
        }
    }

    fn rerun_check_job(&mut self, cx: &mut Context<Self>) {
        let Some(job_id) = self.model.rerun_confirming().map(str::to_owned) else {
            return;
        };
        let Some(repository) = self.repository(copy::PR_RERUN_JOB_FAILED, cx) else {
            self.model.cancel_rerun_confirm();
            return;
        };
        let Some(expected_head) = self.current_head() else {
            self.model.cancel_rerun_confirm();
            let error = Error::Validation { reason: copy::PR_ACTION_NO_HEAD.to_owned() };
            self.report(copy::PR_RERUN_JOB_FAILED, &error, cx);
            return;
        };
        let command = PullRequestCommand::Action(ProviderPullRequestActionRequest {
            repository,
            number: self.model.target().number,
            expected_head,
            action: ProviderPullRequestAction::RerunJob { job_id: job_id.clone() },
        });
        let work = match pull_request_command_work(&self.runtime, None, command.clone()) {
            Ok(work) => work,
            Err(error) => {
                self.model.cancel_rerun_confirm();
                self.report(command.failure_summary(), &error, cx);
                return;
            }
        };
        self.model.start_rerun(&job_id);
        let settled_job = job_id.clone();
        spawn_pull_request_command(
            &command,
            work,
            self.jobs.clone(),
            self.messages.clone(),
            |_: &mut Self, _: &Error, _: &mut Context<Self>| false,
            move |view: &mut Self, delivered, cx| {
                view.model.end_rerun(&settled_job, delivered);
                if delivered {
                    view.messages.update(cx, |messages, cx| {
                        messages.push_severity(
                            MessageSeverity::Info,
                            copy::REVIEW_CHECK_RERUN_QUEUED,
                            None,
                            None,
                            cx,
                        )
                    });
                    view.ci = None;
                    view.load_ci(cx);
                    view.reload_checks(cx);
                }
            },
            cx,
        );
    }

    fn pull_request_bar_action(&mut self, action: PullRequestBarAction, cx: &mut Context<Self>) {
        let Some(row) = self.model.pull_request_row() else {
            let error =
                Error::Validation { reason: copy::REVIEW_PULL_REQUEST_UNAVAILABLE.to_owned() };
            self.report(copy::PR_ACTION_FAILED_TO_START, &error, cx);
            return;
        };
        match self.bar.apply(action, row, self.linked.is_some()) {
            PullRequestBarEffect::None | PullRequestBarEffect::OpenReview(_) => {}
            PullRequestBarEffect::OpenInBrowser(_) => self.open_provider(cx),
            PullRequestBarEffect::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
            PullRequestBarEffect::Run(command) => self.run_pull_request_command(command, cx),
            PullRequestBarEffect::SearchReviewers(query) => {
                let pool = match self.repository.as_ref().and_then(WeakEntity::upgrade) {
                    Some(repository) => repository.read(cx).reviewer_pool(row),
                    None => self.model.target().reviewer_pool(row),
                };
                let revision = self.bar.begin_reviewer_search(pool);
                let runtime = self.runtime.clone();
                let row = row.clone();
                spawn_reviewer_search(
                    revision,
                    move || Ok(runtime.reviewer_candidates(&row, query)),
                    self.messages.clone(),
                    |view: &mut Self| &mut view.bar,
                    Self::pull_request_bar_action,
                    cx,
                );
            }
            PullRequestBarEffect::Refused(reason) => {
                self.messages.update(cx, |messages, cx| messages.push_warning(reason, cx))
            }
            PullRequestBarEffect::Failed(error) => {
                self.report(copy::PR_ACTION_FAILED_TO_START, &error, cx)
            }
        }
        cx.notify();
    }

    fn run_pull_request_command(&mut self, command: PullRequestCommand, cx: &mut Context<Self>) {
        let linked = self.linked.as_ref().map(|linked| linked.path.as_path());
        match pull_request_command_work(&self.runtime, linked, command.clone()) {
            Ok(work) => spawn_pull_request_command(
                &command,
                work,
                self.jobs.clone(),
                self.messages.clone(),
                |view: &mut Self, error: &Error, cx: &mut Context<Self>| {
                    if matches!(
                        error,
                        Error::SwitchMutationRefused {
                            reason: shared_errors::SwitchMutationRefusal::FilesInTheWay { .. },
                            ..
                        }
                    ) {
                        view.report(copy::SWITCH_BLOCKED_OPEN_REPOSITORY, error, cx);
                        true
                    } else {
                        false
                    }
                },
                |view: &mut Self, delivered, cx| {
                    view.bar.finish(delivered);
                    view.refresh_merge_options(true, cx);
                    if delivered {
                        view.refresh(cx);
                    }
                },
                cx,
            ),
            Err(error) => {
                self.bar.finish(false);
                self.report(command.failure_summary(), &error, cx);
            }
        }
    }

    fn apply_snapshot_checks(&mut self, checks: &[ProviderCheck], cx: &mut Context<Self>) {
        self.model.refresh_snapshot_checks(checks);
        self.refresh_check_detail(cx);
        let finished = self.check_detail.log_mut().is_some_and(|log| {
            let running = self.model.check_running(log.job_id());
            let finished = log.running() && !running;
            log.set_running(running);
            finished
        });
        if finished {
            self.reload_searched_check_log(cx);
        }
        cx.notify();
    }

    fn reload_checks(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED, cx) else {
            return;
        };
        let loading = self.runtime.provider_review_status(repository, self.model.target().number);
        self.spawn_tracked(copy::JOB_LOADING_REVIEW_STATUS, loading, cx, |view, outcome, cx| {
            match outcome {
                Ok(status) => {
                    view.apply_checks(&status, cx);
                }
                Err(error) => view.report(copy::REVIEW_LOAD_FAILED, &error, cx),
            }
        });
    }

    fn reload_searched_check_log(&mut self, cx: &mut Context<Self>) {
        let searched = self.check_detail.log().and_then(|log| log.searched().map(str::to_owned));
        self.reload_check_log(searched, cx);
    }

    fn refresh_check_log(&mut self, cx: &mut Context<Self>) {
        let query = self.check_detail.log().and_then(CheckLog::search_query);
        self.reload_check_log(query, cx);
    }

    fn reload_check_log(&mut self, searched: Option<String>, cx: &mut Context<Self>) {
        self.check_log_generation += 1;
        let generation = self.check_log_generation;
        let Some(repository) = self.repository(copy::REVIEW_LOAD_FAILED, cx) else {
            self.check_jump = CheckJump::AtTop;
            self.with_check_log(CheckLog::fail);
            return;
        };
        let Some(log) = self.check_detail.log_mut() else {
            return;
        };
        log.reload();
        let running = log.running();
        let fetching =
            self.runtime.provider_job_log(repository, log.job_id().to_owned(), searched.clone());
        let loading = async move {
            match fetching.await {
                Err(Error::ProviderJobLogUnavailable) if running => Ok(None),
                other => other.map(Some),
            }
        };
        self.spawn_tracked(copy::JOB_LOADING_CHECK_LOG, loading, cx, move |view, outcome, cx| {
            if view.check_log_generation != generation {
                return;
            }
            match (view.check_detail.log_mut(), outcome) {
                (Some(log), Ok(Some(job_log))) => {
                    log.apply(searched, job_log);
                    if view.check_jump == CheckJump::FirstError {
                        log.jump_to_first_error();
                        view.check_jump = CheckJump::AtTop;
                    }
                }
                (Some(log), Ok(None)) => log.pend(),
                (Some(log), Err(error)) => {
                    view.check_jump = CheckJump::AtTop;
                    log.fail();
                    view.report(copy::REVIEW_CHECK_LOG_FAILED, &error, cx);
                }
                (None, _) => {}
            }
            if view.check_detail.log().is_some_and(CheckLog::running) {
                view.schedule_check_log_tick(generation, cx);
            }
        });
        cx.notify();
    }

    fn schedule_check_log_tick(&mut self, generation: u64, cx: &mut Context<Self>) {
        let doublings = self.check_log_ticks.min(theme::CHECK_LOG_BACKOFF_MAX_DOUBLINGS);
        let delay = theme::CHECK_LOG_REFRESH_INTERVAL * 2u32.pow(doublings);
        self.check_log_ticks = self.check_log_ticks.saturating_add(1);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                let live = view.check_log_generation == generation
                    && view.check_detail.log().is_some_and(CheckLog::running);
                if live {
                    view.reload_searched_check_log(cx);
                }
            });
        })
        .detach();
    }

    fn open_check_log_find(&mut self) {
        if self.check_detail.log().is_some() {
            self.check_log_find_focus_pending = true;
        }
    }

    fn close_check_log_find(&mut self) {
        if let Some(log) = self.check_detail.log_mut() {
            log.clear_find();
            self.check_log_focus_pending = true;
        }
    }

    fn step_check_log_find(&mut self, forward: bool) {
        if let Some(log) = self.check_detail.log_mut() {
            log.step(forward);
        }
    }

    fn with_check_log(&mut self, change: impl FnOnce(&mut CheckLog)) {
        if let Some(log) = self.check_detail.log_mut() {
            change(log);
        }
    }

    fn toggle_check_log_wrap(&mut self) {
        let width = flow_width_px(&self.check_log_scroll);
        if let Some(log) = self.check_detail.log_mut() {
            let before = log.row_heights(width);
            log.toggle_wrap();
            let after = log.row_heights(width);
            keep_top(&self.check_log_scroll, &before, &after);
        }
    }

    fn apply_check_log_reveal(&mut self, window: &mut Window) {
        let Some(log) = self.check_detail.log_mut() else {
            return;
        };
        let Some(position) = log.take_reveal() else {
            return;
        };
        let heights = log.row_heights(flow_width_px(&self.check_log_scroll));
        if self.check_log_scroll.bounds().size.height <= px(0.0) {
            window.request_animation_frame();
        }
        jump_to_row(&self.check_log_scroll, &heights, position);
    }

    fn submit_check_log_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let pending = self.check_detail.log().is_some_and(CheckLog::query_pending);
        if !pending {
            self.step_check_log_find(forward);
            return;
        }
        if let Some(reason) = self.check_detail.log().and_then(CheckLog::find_refusal) {
            return self.report(copy::REVIEW_CHECK_LOG_FAILED, &refused(reason), cx);
        }
        self.refresh_check_log(cx);
    }

    fn ticket_open(repository: &Entity<RepositoryView>, review: &Entity<Self>) -> IssueOpen {
        let repository = repository.clone();
        let review = review.clone();
        Rc::new(move |key: &str, click: IssueClick, pointer: Point<Pixels>, cx: &mut App| {
            let stays =
                matches!(click, IssueClick::Card | IssueClick::OpenCard(CardTarget::Link(_)));
            repository.update(cx, |view, cx| view.open_issue(key, click, pointer, cx));
            if !stays {
                let shown = ReviewEvent::ShowRepository(repository.clone());
                review.update(cx, |_, cx| cx.emit(shown));
            }
        })
    }

    pub fn attach_repository(
        &mut self,
        repository: Entity<RepositoryView>,
        cx: &mut Context<Self>,
    ) {
        self.repository_watch = Some(cx.observe(&repository, |view, repository, cx| {
            if repository.read(cx).needs_reviewed_files(view.model.target().number) {
                view.share_reviewed_files(cx);
            }
            cx.notify();
        }));
        self.repository = Some(repository.downgrade());
        self.share_reviewed_files(cx);
        cx.notify();
    }

    fn share_reviewed_files(&self, cx: &mut Context<Self>) {
        let number = self.model.target().number;
        if let Some(repository) = self.repository.as_ref().and_then(WeakEntity::upgrade)
            && repository.read(cx).previews(number)
        {
            let files: Vec<PreviewFile> =
                self.model.files().iter().map(PreviewFile::from).collect();
            let selected = self.model.selected_file().map(PreviewFile::from);
            repository.update(cx, |view, _| view.set_reviewed_files(files, selected));
        }
    }

    fn preview(&mut self, cx: &mut Context<Self>) {
        if let Some(linked) = &self.linked {
            let common = linked.common.clone();
            cx.emit(ReviewEvent::OpenPreview { common, number: self.model.target().number });
        }
    }

    fn probe_preview_runtime(&mut self, cx: &mut Context<Self>) {
        let probing = self.runtime.preview_preflight();
        self.spawn_tracked(copy::REVIEW_PREVIEW_PROBING, probing, cx, |view, outcome, cx| {
            view.preview_card.dismiss();
            view.preview_runtime = match outcome {
                Ok(reasons) => match reasons.first() {
                    None => PreviewRuntimeState::Available,
                    Some(reason) => PreviewRuntimeState::Blocked(*reason),
                },
                Err(error) => {
                    view.report(copy::REVIEW_PREVIEW_PROBE_FAILED, &error, cx);
                    PreviewRuntimeState::ProbeFailed
                }
            };
            cx.notify();
        });
    }

    fn install_preview_runtime(&mut self, cx: &mut Context<Self>) {
        self.install_confirm = false;
        if !matches!(self.preview_runtime, PreviewRuntimeState::Blocked(reason) if reason.is_image())
        {
            return;
        }
        self.preview_runtime = PreviewRuntimeState::Installing;
        let installing = self.runtime.preview_guest_install();
        self.spawn_tracked(
            copy::REVIEW_PREVIEW_RUNTIME_INSTALLING,
            installing,
            cx,
            |view, outcome, cx| match outcome {
                Ok(()) => view.probe_preview_runtime(cx),
                Err(error) => {
                    view.report(copy::REVIEW_PREVIEW_INSTALL_FAILED, &error, cx);
                    view.preview_runtime = PreviewRuntimeState::Blocked(
                        shared_types::preview::PreviewUnavailable::GuestImage,
                    );
                    cx.notify();
                }
            },
        );
        cx.notify();
    }

    fn preview_card_hover(cx: &mut Context<Self>) -> CardHover {
        let entity = cx.entity();
        Rc::new(move |key: &str, entered: bool, pointer: Point<Pixels>, cx: &mut App| {
            entity.update(cx, |view, cx| {
                drive_hover_card(
                    view,
                    |view| &mut view.preview_card,
                    key,
                    (entered, pointer),
                    None,
                    cx,
                )
            })
        })
    }

    fn preview_card_host(&self, cx: &mut Context<Self>) -> Option<Deferred> {
        self.preview_card.open()?;
        let on_hover = keyed_hover(&Self::preview_card_hover(cx), REVIEW_PREVIEW_CARD_KEY);
        let install = cx.entity();
        let panel = preview_runtime_hovercard(
            self.preview_runtime,
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                install.update(cx, |view, cx| {
                    view.preview_card.dismiss();
                    view.install_confirm = true;
                    cx.notify();
                })
            },
        );
        Some(hovercard_host(
            panel.into_any_element(),
            theme::COMMIT_CARD_WIDTH_PX,
            self.preview_card.anchor(),
            on_hover,
            None,
        ))
    }

    fn download_patch(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.model.selected_file() else {
            return;
        };
        let Some(patch) = file.patch.clone() else {
            return;
        };
        let name = patch_download_name(&file.path);
        let Some(linked) = &self.linked else {
            return;
        };
        let picked = cx.prompt_for_new_path(&linked.path, Some(&name));
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Some(destination) = picked_save_path(picked, &messages, cx).await else {
                return;
            };
            let writing = runtime.export_text(destination, patch);
            let outcome = track(&jobs, &messages, copy::JOB_EXPORTING_PATCH, writing, cx).await;
            if let (Err(error), Some(view)) = (outcome, this.upgrade()) {
                view.update(cx, |view, cx| {
                    view.report(copy::REVIEW_PATCH_EXPORT_FAILED, &error, cx)
                });
            }
        })
        .detach();
    }

    fn open_provider(&self, cx: &mut Context<Self>) {
        let url = self.model.request().map(|request| request.web_url.clone());
        open_external(Ok(url), copy::REVIEW_OPEN_FAILED, &self.messages, None, cx);
    }

    fn begin_drag(&mut self, side: SplitSide, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.pane_persistence.cancel_restore();
        let width = self.panes.read(cx).layout(side).width();
        self.drag = Some(SplitDrag::begin(side, side.pointer(event.position), width));
        cx.notify();
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else {
            return;
        };
        if event.pressed_button == Some(MouseButton::Left) {
            let side = drag.side();
            let width = drag.size_at(side.pointer(event.position));
            self.panes.update(cx, |panes, _| panes.layout_mut(side).set_width(width));
        } else {
            self.end_drag(cx);
        }
        cx.notify();
    }

    fn range_row_at(&self, position: Point<Pixels>) -> usize {
        let heights = self.model.diff().row_heights(flow_width_px(&self.scroll));
        let from_top = f32::from(position.y - self.scroll.bounds().origin.y);
        heights.index_at(from_top - f32::from(self.scroll.offset().y))
    }

    fn pointer_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button == Some(MouseButton::Left) {
            self.extend_to_pointer(event.position, cx);
        } else {
            self.end_gesture(cx);
        }
    }

    fn extend_to_pointer(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.model.diff().range_held() {
            return;
        }
        let scrolled = self.autoscroll_range(position);
        let row = self.range_row_at(position);
        if self.model.diff_mut().extend_range_to_row(row) || scrolled {
            cx.notify();
        }
    }

    fn sync_escape_watch(&mut self, cx: &mut Context<Self>) {
        let repository = self.repository.as_ref().and_then(WeakEntity::upgrade);
        let carded = repository.is_some_and(|view| view.read(cx).ticket_card_key().is_some());
        if !self.range_held() && !carded {
            self.escape_watch = None;
        } else if self.escape_watch.is_none() {
            let view = cx.weak_entity();
            self.escape_watch = Some(cx.intercept_keystrokes(move |event, _, cx| {
                if let (KEY_ESCAPE, Some(view)) = (event.keystroke.key.as_str(), view.upgrade()) {
                    view.update(cx, |view, cx| {
                        view.dismiss_ticket(cx);
                        view.end_gesture(cx)
                    });
                }
            }));
        }
    }

    pub(crate) fn release_escape_watch(&mut self) {
        self.escape_watch = None;
    }

    fn dismiss_ticket(&self, cx: &mut Context<Self>) {
        if let Some(repository) = self.repository.as_ref().and_then(WeakEntity::upgrade) {
            repository.update(cx, |view, cx| view.dismiss_ticket_card(cx));
        }
    }

    pub(crate) fn unattached_target(&self) -> Option<&ReviewTarget> {
        let attached = self.repository.as_ref().and_then(WeakEntity::upgrade).is_some();
        (!attached).then(|| self.model.target())
    }

    fn end_gesture(&mut self, cx: &mut Context<Self>) {
        self.autoscroll_at = None;
        self.model.diff_mut().abandon_range();
        self.card_range.abandon();
        self.sync_escape_watch(cx);
        cx.notify();
    }

    fn autoscroll_range(&mut self, position: Point<Pixels>) -> bool {
        let viewport = f32::from(self.scroll.bounds().size.height);
        let from_top = f32::from(position.y - self.scroll.bounds().origin.y);
        let direction = if from_top < theme::DIFF_AUTOSCROLL_EDGE_PX {
            1.0
        } else if from_top > viewport - theme::DIFF_AUTOSCROLL_EDGE_PX {
            -1.0
        } else {
            self.autoscroll_at = None;
            return false;
        };
        let now = Instant::now();
        let elapsed = match self.autoscroll_at.replace(now) {
            Some(last) => {
                now.duration_since(last).as_secs_f32().min(theme::DIFF_AUTOSCROLL_MAX_FRAME_SECONDS)
            }
            None => theme::DIFF_AUTOSCROLL_FIRST_FRAME_SECONDS,
        };
        let step = direction * theme::DIFF_AUTOSCROLL_PX_PER_SECOND * elapsed;
        let deepest =
            self.model.diff().row_heights(flow_width_px(&self.scroll)).deepest_offset(viewport);
        let offset = self.scroll.offset();
        let next = (f32::from(offset.y) + step).clamp(-deepest, 0.0);
        self.scroll.set_offset(point(offset.x, px(next)));
        next != f32::from(offset.y)
    }

    fn finish_pointer(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.model.diff().range_held() {
            self.autoscroll_at = None;
            let row = self.range_row_at(position);
            let target = self.model.diff_mut().finish_range_at_row(row);
            self.model.diff_mut().abandon_range();
            self.compose(target, ComposerSurface::Diff, cx);
        }
        if self.card_range.held() {
            let source = CardLines { constellation: &self.constellation, hunks: &self.card_hunks };
            let target = self.card_range.release(&source);
            self.compose(target, ComposerSurface::Dialog, cx);
        }
        self.sync_escape_watch(cx);
        cx.notify();
    }

    fn gesture_tracker(entity: Entity<Self>) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moved = entity.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        moved.update(cx, |view, cx| view.pointer_moved(event, cx));
                    }
                });
                let released = entity.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        released.update(cx, |view, cx| view.finish_pointer(event.position, cx));
                    }
                });
                let ticked = entity;
                window.on_next_frame(move |window, cx| {
                    let position = window.mouse_position();
                    ticked.update(cx, |view, cx| view.extend_to_pointer(position, cx));
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn reset_width(&mut self, side: SplitSide, cx: &mut Context<Self>) {
        self.panes.update(cx, |panes, _| panes.reset(side));
        self.save_panes(cx);
        cx.notify();
    }

    fn save_panes(&mut self, cx: &mut Context<Self>) {
        let panes = self.panes.read(cx);
        let saved =
            store::SavedPaneWidths { nav: panes.tree().width(), detail: panes.side().width() };
        self.pane_persistence.save(saved, cx);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.save_panes(cx);
        }
    }

    pub fn handle(&mut self, action: ReviewAction, cx: &mut Context<Self>) {
        if !matches!(action, ReviewAction::SetOverflow(_) | ReviewAction::SetVerdictMenu(_)) {
            self.overflow_open = false;
            self.verdict_menu_open = false;
        }
        match action {
            ReviewAction::Back => cx.emit(ReviewEvent::Closed),
            ReviewAction::Runs(intent) => {
                if let Some(run) = self.agent_runs.apply(intent)
                    && let Some(linked) = &self.linked
                {
                    cx.emit(ReviewEvent::OpenAgentRun { common: linked.common.clone(), run });
                }
                cx.notify();
            }
            ReviewAction::Refresh => {
                self.refresh(cx);
            }
            ReviewAction::OpenProvider => {
                self.open_provider(cx);
            }
            ReviewAction::CopyOid => {
                if let Some(request) = self.model.request() {
                    cx.write_to_clipboard(ClipboardItem::new_string(request.head_oid.clone()));
                }
            }
            ReviewAction::CopyLink => {
                if let Some(request) = self.model.request() {
                    cx.write_to_clipboard(ClipboardItem::new_string(request.web_url.clone()));
                }
            }
            ReviewAction::LinkRepository => cx.emit(ReviewEvent::OpenRepository),
            ReviewAction::Reanalyze => {
                self.load_constellation(cx);
            }
            ReviewAction::Preview => self.preview(cx),
            ReviewAction::ConfirmInstallPreviewRuntime => self.install_preview_runtime(cx),
            ReviewAction::CancelInstallPreviewRuntime => self.install_confirm = false,
            ReviewAction::DownloadPatch => self.download_patch(cx),
            ReviewAction::SetOverflow(open) => {
                self.overflow_open = open;
                self.verdict_menu_open = false;
                if open && !self.model.issue_options_loaded() {
                    self.load_issue_options(cx);
                }
            }
            ReviewAction::SetVerdictMenu(open) => {
                self.verdict_menu_open = open;
                self.overflow_open = false;
            }
            ReviewAction::Merge => {
                self.pull_request_bar_action(PullRequestBarAction::MergeShortcut, cx)
            }
            ReviewAction::AutoMerge => {
                self.pull_request_bar_action(PullRequestBarAction::AutoMergeShortcut, cx)
            }
            ReviewAction::SetStackModal(open) => self.stack_open = open,
            ReviewAction::ChooseStack(index) => {
                self.stack.choose(index);
                self.load_join_gate(cx);
            }
            ReviewAction::ToggleIssue { key, link } => self.toggle_issue(key, link, cx),
            ReviewAction::SelectFile(index) => self.select(index, cx),
            ReviewAction::ToggleDirectory(path) => {
                if let Err(error) = self.model.toggle_directory(&path) {
                    self.report(copy::REVIEW_DIFF_FAILED, &error, cx);
                }
            }
            ReviewAction::PreviousFile => self.step_selection(-1, cx),
            ReviewAction::NextFile => self.step_selection(1, cx),
            ReviewAction::SetMode(mode) => self.set_mode(mode, cx),
            ReviewAction::DiffHunk { forward } => self.step_hunk(forward, cx),
            ReviewAction::StepThread { forward } => self.step_thread(forward, cx),
            ReviewAction::OpenSubmit(verdict) => {
                if !self.refuse_open_edit(copy::REVIEW_SUBMIT_FAILED, cx)
                    && self.model.verdict_block(verdict).is_none()
                {
                    self.discard_draft_composer(cx);
                    self.model.form_mut().open(verdict);
                }
            }
            ReviewAction::SubmitReview => {
                if !self.refuse_open_edit(copy::REVIEW_SUBMIT_FAILED, cx) {
                    self.submit(cx);
                }
            }
            ReviewAction::CancelSubmit => self.model.form_mut().close(),
            ReviewAction::TypeBody(body) => self.type_body(body),
            ReviewAction::InsertSuggestion => self.insert_suggestion(cx),
            ReviewAction::Thread(intent) => self.thread_intent(intent, cx),
            ReviewAction::SubmitThreadCompose => self.submit_thread_compose(cx),
            ReviewAction::CancelThreadCompose => self.cancel_thread_compose(),
            ReviewAction::SelectSideTab(tab) => {
                self.model.set_side_tab(tab);
                if tab == ReviewSideTab::Checks {
                    self.load_ci(cx);
                }
            }
            ReviewAction::OpenCheck(check) => match check.log_job() {
                Some(job_id) => self.open_check(job_id, CheckJump::AtTop, cx),
                None => self.show_check(*check, CheckJump::AtTop, cx),
            },
            ReviewAction::JumpToCheckError(job_id) => {
                self.open_check(&job_id, CheckJump::FirstError, cx)
            }
            ReviewAction::CloseCheckLog => {
                self.model.cancel_rerun_confirm();
                self.check_log_generation += 1;
                self.check_detail = CheckDetail::default();
                self.check_jump = CheckJump::AtTop;
            }
            ReviewAction::CopyCheckLog => self.copy_check_log(cx),
            ReviewAction::OpenCheckUrl(url) => {
                open_external(Ok(url), copy::REVIEW_CHECK_OPEN_FAILED, &self.messages, None, cx)
            }
            ReviewAction::RerunCheckJob(job_id) => self.model.ask_rerun(job_id),
            ReviewAction::ConfirmRerunCheckJob => self.rerun_check_job(cx),
            ReviewAction::CancelRerunCheckJob => {
                self.model.cancel_rerun_confirm();
            }
            ReviewAction::OpenCheckLogFind => self.open_check_log_find(),
            ReviewAction::CloseCheckLogFind => self.close_check_log_find(),
            ReviewAction::NextCheckLogError => self.with_check_log(|log| log.step_error(true)),
            ReviewAction::PreviousCheckLogError => self.with_check_log(|log| log.step_error(false)),
            ReviewAction::ToggleCheckLogWrap => self.toggle_check_log_wrap(),
            ReviewAction::ToggleCheckLogTimestamps => {
                self.with_check_log(CheckLog::toggle_timestamps)
            }
            ReviewAction::CollapseCheckLogGroups(collapsed) => {
                self.with_check_log(|log| log.set_all_collapsed(collapsed))
            }
            ReviewAction::ToggleCheckLogGroup(group) => {
                self.with_check_log(|log| log.toggle_group(group))
            }
            ReviewAction::SaveDraftComment => self.save_draft_comment(cx),
            ReviewAction::CommentNow => self.comment_now(cx),
            ReviewAction::OpenConversationComment => {
                self.open_thread_compose(Ok((ThreadComposeKind::Conversation, String::new())), cx)
            }
            ReviewAction::EditProviderPending => {
                let target = self.model.pending_edit_target();
                self.open_thread_compose(target, cx)
            }
            ReviewAction::SubmitProviderPending(action) => {
                if !self.threads_writing.contains(&WriteKey::Pending) {
                    self.write_thread(ThreadWrite::SubmitPending(action), cx)
                }
            }
            ReviewAction::AskDeleteProviderPending => self.confirming_pending_delete = true,
            ReviewAction::ConfirmDeleteProviderPending => {
                if !self.threads_writing.contains(&WriteKey::Pending) {
                    self.confirming_pending_delete = false;
                    self.write_thread(ThreadWrite::DeletePending, cx)
                }
            }
            ReviewAction::CancelDeleteProviderPending => self.confirming_pending_delete = false,
            ReviewAction::CancelDraftComment => self.cancel_draft_composer(cx),
            ReviewAction::BeginDraftEdit(index) => self.drafts.begin_inline_edit(index),
            ReviewAction::TypeDraftEdit(buffer) => self.drafts.set_inline_buffer(buffer),
            ReviewAction::CancelDraftEdit => self.drafts.cancel_inline_edit(),
            ReviewAction::DeleteDraftComment(index) => self.delete_draft_comment(index, cx),
            ReviewAction::RecoverDraft(action) => self.recover_draft(action, cx),
            ReviewAction::ToggleNode => {
                if let Some(unit) = self.constellation.selected() {
                    self.canvas_action(CanvasAction::ToggleHunk(unit), cx);
                }
            }
            ReviewAction::Zoom(direction) => {
                let at = canvas_centre(&self.canvas_bounds);
                self.canvas_action(CanvasAction::Zoom { direction, at }, cx)
            }
            ReviewAction::Fit => self.canvas_action(CanvasAction::Fit, cx),
            ReviewAction::MarkRead => match self.constellation.selected() {
                Some(unit) if self.mode == ReviewMode::Constellation => {
                    self.canvas_action(CanvasAction::ToggleReviewed(unit), cx)
                }
                _ => self.toggle_reviewed(cx),
            },
            ReviewAction::StackNeighbour(delta) => {
                match self.stack.neighbour(delta, self.model.target()) {
                    Some(target) => cx.emit(ReviewEvent::OpenReview(target)),
                    None => {
                        let reason = match self.stack {
                            ReviewStackNav::Absent => copy::REVIEW_STACK_ABSENT,
                            ReviewStackNav::Unlinked => copy::REVIEW_LINK_REQUIRED,
                            _ => copy::REVIEW_STACK_NO_NEIGHBOUR,
                        };
                        let error = Error::Validation { reason: reason.to_owned() };
                        self.report(copy::REVIEW_STACK_NAVIGATION_FAILED, &error, cx);
                    }
                }
            }
            ReviewAction::ListNeighbour(delta) => {
                if let Some(target) = self.model.target().list_neighbour(delta) {
                    cx.emit(ReviewEvent::StepReview(target));
                }
            }
            ReviewAction::ToggleTree => self.panes.update(cx, |panes, _| panes.toggle_tree()),
            ReviewAction::ToggleGroups => {
                if let Some(analysis) = self.analysis.as_mut() {
                    analysis.toggle_groups();
                }
            }
            ReviewAction::SelectGroup(index) => {
                if let Some(analysis) = self.analysis.as_mut() {
                    analysis.select_group(index);
                }
            }
            ReviewAction::ToggleGroupFile(path) => {
                if let Some(analysis) = self.analysis.as_mut() {
                    analysis.toggle_file(path);
                }
            }
            ReviewAction::OpenSection { path, line } => self.open_in_files(&path, line, cx),
            ReviewAction::ScopeTreeToGroup => {
                let paths = self
                    .analysis
                    .iter()
                    .flat_map(|analysis| analysis.selected_paths())
                    .map(str::to_owned)
                    .collect();
                self.scope_tree(Some(paths), cx);
            }
            ReviewAction::ClearTreeScope => self.scope_tree(None, cx),
            ReviewAction::OpenStackLayer(index) => {
                self.stack_open = false;
                if let Some(target) = self.stack.sibling(index, self.model.target()) {
                    cx.emit(ReviewEvent::OpenReview(target));
                }
            }
        }
        cx.notify();
    }
}

impl Render for ReviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        report_syntax_failures(&self.messages, cx);
        let visible = self.visible_files();
        self.model.protect_files(visible);
        let check_log_find = self.check_log_find.get_or_insert_with(|| {
            SearchInput::with_enter(
                copy::REVIEW_CHECK_LOG_FIND_PLACEHOLDER,
                window,
                cx,
                |view, query, _, cx| {
                    if let Some(log) = view.check_detail.log_mut() {
                        log.find_mut().set_query(query);
                    }
                    cx.notify();
                },
                |view, forward, cx| {
                    view.submit_check_log_find(forward, cx);
                    cx.notify();
                },
            )
        });
        if let Some(log) = self.check_detail.log() {
            check_log_find.sync(log.find().query(), window, cx);
        }
        if std::mem::take(&mut self.check_log_focus_pending) {
            window.focus(&self.check_log_focus, cx);
        }
        if std::mem::take(&mut self.check_log_find_focus_pending) {
            check_log_find.focus(window, cx);
        }
        let check_log_find = check_log_find.state().clone();
        self.apply_check_log_reveal(window);
        let entity = cx.entity();
        let on_action: ReviewHandler = {
            let entity = entity.clone();
            Rc::new(move |action, cx: &mut App| {
                entity.update(cx, |view, cx| view.handle(action, cx))
            })
        };
        let on_layout: LayoutAction = {
            let entity = entity.clone();
            Rc::new(move |layout: DiffLayout, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.model.diff_mut().set_layout(layout);
                    cx.notify();
                })
            })
        };
        let on_focus: FocusAction = {
            let entity = entity.clone();
            Rc::new(move |cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.diff_focused = !view.diff_focused;
                    cx.notify();
                })
            })
        };
        let on_close: CloseAction = {
            let entity = entity.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    if view.draft_saving() {
                        return;
                    }
                    view.discard_draft_composer(cx);
                    view.pending_jump = None;
                    view.model.deselect();
                    cx.notify();
                })
            })
        };
        let hunk_action = self.revert_action(cx);
        let on_fold: GapAction = {
            let entity = entity.clone();
            Rc::new(move |file, hunk, intent, cx: &mut App| {
                entity.update(cx, |view, cx| {
                    view.model.diff_mut().fold(file, hunk, intent);
                    cx.notify();
                })
            })
        };
        let no_less: FocusAction = Rc::new(|_| {});
        let on_hunk_step: HunkStepAction = {
            let entity = entity.clone();
            Rc::new(move |forward: bool, cx: &mut App| {
                entity.update(cx, |view, cx| view.step_hunk(forward, cx))
            })
        };
        let on_range: RangeAction = {
            let entity = entity.clone();
            Rc::new(move |gesture, cx: &mut App| {
                entity.update(cx, |view, cx| view.range_gesture(gesture, cx))
            })
        };
        let on_mark: FocusAction = {
            let entity = entity.clone();
            Rc::new(move |cx: &mut App| entity.update(cx, |view, cx| view.toggle_reviewed(cx)))
        };
        let on_wrap: FocusAction = {
            let entity = entity.clone();
            Rc::new(move |cx: &mut App| {
                entity.update(cx, |view, cx| {
                    let width = flow_width_px(&view.scroll);
                    let before = view.model.diff().row_heights(width);
                    view.model.diff_mut().toggle_wrap();
                    let after = view.model.diff().row_heights(width);
                    keep_top(&view.scroll, &before, &after);
                    cx.notify();
                })
            })
        };
        let on_thread: ThreadAction = {
            let entity = entity.clone();
            Rc::new(move |intent: ThreadIntent, cx: &mut App| {
                entity.update(cx, |view, cx| view.thread_intent(intent, cx))
            })
        };
        let composer: Option<ComposerBuilder> = self.drafts.diff_composer().map(|composer| {
            let on_action = on_action.clone();
            let title = composer.title().to_owned();
            let body = composer.body().to_owned();
            let blocked = composer.block();
            let busy = composer.saving();
            let new_side = composer.target().side == DiffSide::New;
            Rc::new(move || {
                layout::column(layout::COMPACT)
                    .px(px(theme::SPACE_16_PX))
                    .child(muted_text(title.clone()))
                    .child(draft_editor(
                        DraftEditor {
                            field: REVIEW_COMPOSER_FIELD_ID.into(),
                            save_id: REVIEW_COMPOSER_SAVE_ID.into(),
                            cancel_id: REVIEW_COMPOSER_CANCEL_ID.into(),
                            placeholder: copy::REVIEW_DRAFT_PLACEHOLDER,
                            save_label: if busy {
                                copy::REVIEW_DRAFT_SAVING
                            } else {
                                copy::REVIEW_DRAFT_SAVE
                            },
                            cancel_label: copy::CANCEL,
                            buffer: &body,
                            height_px: theme::REVIEW_BODY_MIN_HEIGHT_PX,
                            blocked,
                            busy,
                            readonly: busy,
                            autofocus: true,
                            type_text: ReviewAction::TypeBody,
                            save: ReviewAction::SaveDraftComment,
                            cancel: ReviewAction::CancelDraftComment,
                            extra: Some(DraftEditorExtra {
                                id: REVIEW_COMPOSER_NOW_ID.into(),
                                label: copy::REVIEW_COMMENT_NOW,
                                action: ReviewAction::CommentNow,
                            }),
                        },
                        &on_action,
                    ))
                    .child(button(
                        ButtonKind::Secondary,
                        REVIEW_COMPOSER_SUGGEST_ID,
                        copy::REVIEW_DRAFT_INSERT_SUGGESTION,
                        press_if(
                            !busy && new_side,
                            action_click(&on_action, ReviewAction::InsertSuggestion),
                        ),
                    ))
                    .into_any_element()
            }) as ComposerBuilder
        });
        let on_dependency_token = dependency_token_hover(
            |view: &mut Self, token| view.dependencies.pointer(token),
            |view: &mut Self| &mut view.dependency_card,
            |_, cx| cx.notify(),
            cx,
        );
        let dependency_card = self.dependency_card_host(cx);
        let on_blame: FocusAction = {
            let entity = entity.clone();
            Rc::new(move |cx: &mut App| entity.update(cx, |view, cx| view.toggle_blame(cx)))
        };
        let on_blame_hover = Self::blame_hover_action(&entity);
        let on_lfs_download: LfsDownloadAction = {
            let entity = entity.clone();
            Rc::new(move |target: LfsDownloadTarget, cx: &mut App| {
                entity.update(cx, |view, cx| view.start_lfs_download(target, cx));
            })
        };
        let lfs_remote = match &self.linked {
            Some(linked) => is_remote_path(&linked.path),
            None => true,
        };
        let picture_of = |email: &str| self.model.picture_of(email);
        let head = self.model.blame_target().map(|target| target.revision);
        let blame_card = self.blame_card_host(cx);
        let ticketed = self.repository.as_ref().and_then(WeakEntity::upgrade).map(|repository| {
            let (prefixes, provider_path) = repository.read(cx).shared_issue_binding();
            let on_open = Self::ticket_open(&repository, &entity);
            let on_hover = RepositoryView::ticket_hover(&repository);
            (repository, prefixes, provider_path, on_open, on_hover)
        });
        let tickets = ticketed.as_ref().map(|(_, prefixes, provider_path, on_open, on_hover)| {
            let binding = ReferenceBinding { prefixes, provider_path: provider_path.as_deref() };
            TicketLinks { binding, on_open, on_hover }
        });
        let ticket_card = ticketed.as_ref().and_then(|(repository, _, _, on_open, _)| {
            repository.read(cx).issue_card_host(repository, on_open)
        });
        let diff = diff_viewer(
            &DiffViewer {
                tickets,
                model: self.model.diff(),
                scroll: &self.scroll,
                hunk_action: hunk_action.as_ref(),
                line_action: None,
                range_action: (self.drafts.can_comment() && self.drafts.composer().is_none())
                    .then_some(&on_range),
                composer: composer.as_ref(),
                focused: self.diff_focused,
                on_focus: &on_focus,
                on_close: &on_close,
                close_focus: &self.close_focus,
                on_edit: None,
                tools: None,
                blame: head.as_deref().map(|revision| BlameTools {
                    revision,
                    on_blame: self.linked.is_some().then_some(&on_blame),
                    on_blame_hover: &on_blame_hover,
                    blame_highlight: self.blame_card.hovered(),
                    blame: &self.blame,
                    picture_of: &picture_of,
                }),
                on_context: &on_fold,
                on_less_all: &no_less,
                on_hunk_step: &on_hunk_step,
                on_wrap: &on_wrap,
                dependencies: Some(DependencyLens {
                    model: &self.dependencies,
                    on_token: &on_dependency_token,
                }),
                agent_markers: None,
                on_thread: Some(&on_thread),
                review_mark: self.model.selected().map(|_| ReviewMarkControl {
                    on: self.model.selected_reviewed() == Some(true),
                    available: self.model.selected_reviewed().is_some(),
                    saving: self.saving_marks,
                    on_toggle: &on_mark,
                }),
                relation: None,
                on_lfs_download: &on_lfs_download,
                lfs_remote,
            },
            &on_layout,
        );
        let header = self.model.header();
        let target = self.model.target();
        let verdicts = ReviewVerdict::ALL
            .map(|verdict| VerdictControl { verdict, blocked: self.model.verdict_block(verdict) });
        let pending_edit = self.drafts.inline_edit().map(|(index, buffer, blocked)| PendingEdit {
            index,
            buffer,
            blocked,
        });
        let group_files: Vec<GroupFile<'_>> = self
            .analysis
            .iter()
            .flat_map(|analysis| analysis.selected_paths())
            .map(|path| self.model.group_file(path))
            .collect();
        let form = self.model.form();
        let dialog_composer = self.drafts.dialog_composer();
        let dialog_props = match (&self.thread_compose, dialog_composer, form.verdict()) {
            (Some(compose), _, _) => Some(ReviewSubmitDialog {
                title: compose.title(),
                placeholder: copy::THREAD_COMPOSE_PLACEHOLDER,
                confirm_label: compose.confirm_label(),
                busy_label: copy::THREAD_COMPOSE_BUSY,
                confirm: ReviewAction::SubmitThreadCompose,
                cancel: ReviewAction::CancelThreadCompose,
                type_text: ReviewAction::TypeBody,
                body: compose.body(),
                submitting: compose.saving(),
                blocked: compose.block(),
            }),
            (None, Some(composer), _) => Some(ReviewSubmitDialog {
                title: composer.title(),
                placeholder: copy::REVIEW_DRAFT_PLACEHOLDER,
                confirm_label: copy::REVIEW_DRAFT_SAVE,
                busy_label: copy::REVIEW_DRAFT_SAVING,
                confirm: ReviewAction::SaveDraftComment,
                cancel: ReviewAction::CancelDraftComment,
                type_text: ReviewAction::TypeBody,
                body: composer.body(),
                submitting: composer.saving(),
                blocked: composer.block(),
            }),
            (None, None, Some(verdict)) => Some(ReviewSubmitDialog {
                title: verdict.dialog_title(),
                placeholder: copy::REVIEW_BODY_PLACEHOLDER,
                confirm_label: copy::REVIEW_SUBMIT_CONFIRM,
                busy_label: copy::REVIEW_SUBMIT_CONFIRM,
                confirm: ReviewAction::SubmitReview,
                cancel: ReviewAction::CancelSubmit,
                type_text: ReviewAction::TypeBody,
                body: form.body(),
                submitting: false,
                blocked: form.block().or_else(|| self.model.verdict_block(verdict)),
            }),
            (None, None, None) => None,
        };
        let dialog = dialog_props.map(|props| {
            review_submit_dialog(
                &props,
                &self.submit_focus,
                cx.listener(|this, event: &KeyDownEvent, _, cx| this.submit_key(event, cx)),
                &on_action,
            )
        });
        let on_preview_hover = Self::preview_card_hover(cx);
        let install_dialog = self.install_confirm.then(|| {
            scrim_modal(discard_confirmation(
                REVIEW_PREVIEW_INSTALL_CONFIRMATION,
                copy::REVIEW_PREVIEW_INSTALL,
                copy::REVIEW_PREVIEW_INSTALL_SUBJECT,
                copy::REVIEW_PREVIEW_INSTALL_WARNING,
                copy::REVIEW_PREVIEW_INSTALL,
                Box::new(action_click(&on_action, ReviewAction::ConfirmInstallPreviewRuntime)),
                Box::new(action_click(&on_action, ReviewAction::CancelInstallPreviewRuntime)),
            ))
        });
        let preview_card = self.preview_card_host(cx);
        let check_log_dialog = self.check_detail.0.as_ref().map(|(check, log)| {
            check_log_modal(
                &CheckLogModal {
                    check,
                    log: log.as_ref(),
                    rerun: RerunUi {
                        in_flight: check
                            .job_id
                            .as_deref()
                            .is_some_and(|id| self.model.rerun_in_flight(id)),
                        confirming: self.model.rerun_confirming(),
                    },
                    focus: &self.check_log_focus,
                    find: &check_log_find,
                    scroll: &self.check_log_scroll,
                },
                &on_action,
            )
        });
        let repository = self.repository.as_ref().and_then(WeakEntity::upgrade);
        let (dock, preview_form) = repository
            .as_ref()
            .and_then(|repository| {
                let view = repository.read(cx);
                let dock = view.preview_dock(self.model.target().number)?;
                let on_preview = RepositoryView::preview_handler(repository);
                let form = view.preview_form(&on_preview);
                Some(((dock, on_preview), form))
            })
            .unzip();
        let on_bar: RepositoryPullRequestsHandler = {
            let entity = entity.clone();
            let messages = self.messages.clone();
            Rc::new(move |action, cx: &mut App| match action {
                RepositoryPullRequestsAction::Bar(bar) => {
                    entity.update(cx, |view, cx| view.pull_request_bar_action(*bar, cx))
                }
                RepositoryPullRequestsAction::Comparison(_)
                | RepositoryPullRequestsAction::Sync
                | RepositoryPullRequestsAction::Select(_)
                | RepositoryPullRequestsAction::PlanStack
                | RepositoryPullRequestsAction::ToggleMark(_)
                | RepositoryPullRequestsAction::ToggleStack(_)
                | RepositoryPullRequestsAction::TakeMarkedOffline
                | RepositoryPullRequestsAction::TakeRepositoryOffline
                | RepositoryPullRequestsAction::AskReleaseRepositoryOffline
                | RepositoryPullRequestsAction::CancelReleaseRepositoryOffline
                | RepositoryPullRequestsAction::ReleaseRepositoryOffline
                | RepositoryPullRequestsAction::RefreshCi
                | RepositoryPullRequestsAction::EditLocal(..)
                | RepositoryPullRequestsAction::SetStateFilter(_)
                | RepositoryPullRequestsAction::StartViewNaming
                | RepositoryPullRequestsAction::EditViewName(_)
                | RepositoryPullRequestsAction::SubmitViewName
                | RepositoryPullRequestsAction::CancelViewName
                | RepositoryPullRequestsAction::RemoveView(_)
                | RepositoryPullRequestsAction::CreateLocal
                | RepositoryPullRequestsAction::CancelLocal
                | RepositoryPullRequestsAction::SetLocalMenu(_)
                | RepositoryPullRequestsAction::PickLocal(..)
                | RepositoryPullRequestsAction::OpenLocal(_)
                | RepositoryPullRequestsAction::PickSuggestion(_)
                | RepositoryPullRequestsAction::CloseSuggestions
                | RepositoryPullRequestsAction::ReplaceToken { .. }
                | RepositoryPullRequestsAction::SetQuery(_)
                | RepositoryPullRequestsAction::SelectView(..)
                | RepositoryPullRequestsAction::SetFacetMenu(_)
                | RepositoryPullRequestsAction::ToggleFacet(..)
                | RepositoryPullRequestsAction::Preview(..) => {
                    let error =
                        Error::Validation { reason: copy::REVIEW_ACTION_UNHANDLED.to_owned() };
                    messages.update(cx, |messages, cx| {
                        messages.push_error(copy::REVIEW_ACTION_UNHANDLED, &error, cx)
                    })
                }
            })
        };
        let overview = match self.model.pull_request_row() {
            Some(row) => pull_request_detail(
                &PullRequestDetail {
                    placement: DetailPlacement::Pane,
                    confirmation: self.bar.confirmation(row),
                    row,
                    ci: None,
                    preview: None,
                    comparison: None,
                    conversation: None,
                    issues: &[],
                    on_issue: None,
                    bar: PullRequestBarView {
                        review_open: true,
                        ..self.bar.view_for(row, self.linked.is_some())
                    },
                    outbox: None,
                },
                &on_bar,
            ),
            None => pull_request_detail_loading(),
        };
        let pending_rows = self.drafts.rows();
        let pending_controls = self.drafts.controls(self.current_head().as_deref());
        let canvas_size = self.canvas_bounds.get();
        self.constellation.settle((canvas_size.width, canvas_size.height));
        let on_canvas: CanvasHandler = {
            let entity = entity.clone();
            Rc::new(move |action, cx: &mut App| {
                entity.update(cx, |view, cx| view.canvas_action(action, cx))
            })
        };
        let (level, selected) = (self.constellation.level(), self.constellation.selected());
        let mut held = std::mem::take(&mut self.card_hunks);
        let source_revision = self.model.diff().source_revision();
        let (card_rows, hunks): (HashMap<usize, CardRows>, HashMap<usize, CardHunk>) = self
            .constellation
            .constellation()
            .map(|constellation| {
                constellation
                    .nodes()
                    .iter()
                    .enumerate()
                    .filter(|(unit, _)| constellation.detailed(*unit, level, selected))
                    .filter_map(|(unit, node)| {
                        let lines = self.model.hunk_lines(&node.path, node.lines)?;
                        let notes = self.card_notes(node);
                        let threads = self.card_threads(node);
                        let anchors: Vec<i64> = notes
                            .iter()
                            .map(|note| note.line)
                            .chain(threads.iter().map(|thread| thread.line))
                            .collect();
                        let first_note_row = first_note_row(&lines, &anchors);
                        let thread_rows: usize =
                            threads.iter().map(|thread| thread.block.rows).sum();
                        let rows = CardRows {
                            lines: lines.len(),
                            notes: notes.len() + thread_rows,
                            reviewed: self.model.marks_available()
                                && self.model.marks().progress(&node.nodes).complete(),
                            first_note_row,
                        };
                        let hunk = match held.remove(&unit) {
                            Some(hunk)
                                if hunk.path == node.path
                                    && hunk.lines == lines
                                    && hunk.source_revision == source_revision =>
                            {
                                hunk
                            }
                            _ => CardHunk::new(&node.path, lines, self.model.diff()),
                        };
                        Some(((unit, rows), (unit, hunk)))
                    })
                    .collect::<Vec<_>>()
            })
            .into_iter()
            .flatten()
            .unzip();
        self.constellation.set_card_rows(card_rows);
        self.card_hunks = hunks;
        let canvas = (self.mode == ReviewMode::Constellation).then(|| {
            node_canvas(
                &NodeCanvas {
                    session: &self.constellation,
                    bounds: &self.canvas_bounds,
                    focus: &self.canvas_focus,
                    hunks: &|unit: usize| self.card_hunks.get(&unit),
                    review: &|unit: &WalkUnit| self.card_review(unit),
                    commenting: self.drafts.can_comment(),
                    tickets,
                },
                &on_canvas,
            )
        });
        let issue_entries = self.model.issue_menu_entries();
        let issue_keys = self.model.issue_keys();
        let (step_selected, step_count) = self.constellation.step_position();
        let dragging = self.drag.is_some();
        let (tree_width, tree_collapsed, side_width, preview_width) = {
            let panes = self.panes.read(cx);
            let available = f32::from(window.viewport_size().width);
            let preview = panes.preview_width(available);
            let docked = if dock.is_some() { preview + theme::SPLIT_HIT_PX } else { 0.0 };
            (
                panes.tree().rendered_width(),
                panes.tree().is_collapsed(),
                panes.side_width(available - docked),
                preview,
            )
        };
        let registry = cx.global::<ShortcutRegistry>();
        let list_hints = (
            registry.hint(copy::REVIEW_LIST_PREVIOUS_HINT, REVIEW_PREVIOUS_PULL_REQUEST_ID),
            registry.hint(copy::REVIEW_LIST_NEXT_HINT, REVIEW_NEXT_PULL_REQUEST_ID),
        );
        let handle = |id: &'static str, side: SplitSide| {
            split_pane_handle(
                id,
                dragging,
                side.axis(),
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.begin_drag(side, event, cx)
                }),
                cx.listener(move |this, _: &ClickEvent, _, cx| this.reset_width(side, cx)),
            )
        };
        let tree_handle = handle(REVIEW_TREE_HANDLE_ID, SplitSide::ReviewTree);
        let side_handle = handle(REVIEW_SIDE_HANDLE_ID, SplitSide::ReviewSide);
        let preview = dock.map(|(dock, on_preview)| {
            div()
                .flex()
                .flex_none()
                .min_h_0()
                .child(handle(REVIEW_PREVIEW_HANDLE_ID, SplitSide::ReviewPreview))
                .child(review_preview_dock(&dock, preview_width, &on_preview))
        });
        review_workspace(
            &ReviewWorkspace {
                header: header.as_ref(),
                title: SharedString::from(target.tab_title()),
                repository: &target.full_path,
                state: target.state.as_ref(),
                availability: self.model.availability(),
                loading: self.loading,
                overflow_open: self.overflow_open,
                verdict_menu_open: self.verdict_menu_open,
                stack: self.stack.layers(),
                stack_designation: target.stack_designation.as_deref(),
                list: target.list_position(),
                issue_entries: &issue_entries,
                tree_width,
                tree_collapsed,
                list_hints,
                side_width,
                rows: self.model.rows(),
                file_count: self.model.file_count(),
                changed_total: self.model.changed_file_total(),
                files_empty: self.model.files_empty(),
                selected: self.model.selected(),
                mode: self.mode,
                step_selected,
                step_count,
                tree_scroll: &self.tree_scroll,
                tree_scoped: self.model.scoped(),
                marks_available: self.model.marks_available(),
                notice: self.model.file_notice(self.linked.is_some()),
                preview_block: self.linked.is_none().then_some(copy::REVIEW_PREVIEW_UNLINKED),
                preview_hover: matches!(
                    self.preview_runtime,
                    PreviewRuntimeState::Installing
                        | PreviewRuntimeState::Blocked(_)
                        | PreviewRuntimeState::ProbeFailed
                )
                .then_some(&on_preview_hover),
                patch_block: self
                    .linked
                    .is_none()
                    .then_some(copy::REVIEW_PATCH_UNLINKED)
                    .or(self.model.patch_block()),
                credential_pending: self.credential_pending,
                issues: &issue_keys,
                on_issue: ticketed.as_ref().map(|(_, _, _, on_open, _)| on_open),
                link_available: self.repository_unlinked(),
                analysis_busy: self.constellation.loading(),
                verdicts: &verdicts,
                side: ReviewSide {
                    tab: self.model.side_tab(),
                    threads: self.model.threads(),
                    thread_ui: self.model.diff().thread_ui(),
                    list: &self.side_list,
                    threads_status: self.model.threads_status(),
                    pending_review: self.model.pending_review(),
                    confirming_pending_delete: self.confirming_pending_delete,
                    pending_busy: self.threads_writing.contains(&WriteKey::Pending),
                    pending_stale: self.model.pending_review_stale(),
                    checks: self.model.checks(),
                    checks_empty: self.model.checks_empty(),
                    check_runs: self.model.check_runs(),
                    now_seconds: chrono::Utc::now().timestamp(),
                    ci: self.ci.as_ref(),
                    pending: &pending_rows,
                    pending_phase: self.drafts.phase(),
                    pending_controls,
                    pending_edit,
                    analysis: self.analysis.as_ref(),
                    group_files: &group_files,
                    selected_file: self.model.selected(),
                    analysis_state: self.constellation.state(),
                    ownership: self.ownership.rows(),
                    runs: &self.agent_runs,
                },
            },
            diff,
            ReviewGutters { tree: tree_handle, side: side_handle },
            canvas,
            preview,
            overview,
            &on_action,
        )
        .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| this.dismiss_ticket(cx)))
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag_to(event, cx)))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, event: &MouseUpEvent, _, cx| {
                this.end_drag(cx);
                this.finish_pointer(event.position, cx);
            }),
        )
        .children(self.range_held().then(|| Self::gesture_tracker(entity.clone())))
        .children(dialog)
        .children(install_dialog)
        .children(self.stack_open.then(|| stack_modal(&self.stack, &on_action)))
        .children(preview_card)
        .children(dependency_card)
        .children(blame_card)
        .children(ticket_card)
        .children(check_log_dialog)
        .children(preview_form.flatten())
    }
}

struct CardLines<'a> {
    constellation: &'a ConstellationSession,
    hunks: &'a HashMap<usize, CardHunk>,
}

impl RangeSource for CardLines<'_> {
    fn range_lines(&self, anchor: LineAnchor) -> Option<(&str, Cow<'_, [DiffLine]>)> {
        let node = self.constellation.constellation()?.nodes().get(anchor.file)?;
        let hunk = self.hunks.get(&anchor.file)?;
        Some((node.path.as_str(), Cow::Borrowed(hunk.lines.as_slice())))
    }
}

fn first_note_row(lines: &[DiffLine], anchors: &[i64]) -> usize {
    for (offset, line) in lines.iter().enumerate() {
        if anchors.iter().any(|anchor| line.new_lineno.map(i64::from) == Some(*anchor)) {
            return offset;
        }
    }
    lines.len()
}
