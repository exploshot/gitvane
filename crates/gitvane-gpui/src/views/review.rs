mod checks;
mod comments;
mod commits;
use commits::DiffSlot;
use texts::Caption;
mod file_diff;
mod loading;
mod rendering;

use super::pull_request_preview::PreviewPreflightRefreshed;
use super::pull_request_text::{PullRequestTextEditor, PullRequestTextHost};
use crate::clipboard::copy_to_clipboard;
use crate::messages::{
    MessageCentre, MessageKey, MessageKind, MessageSeverity, deliver_from_task, push_failure,
    push_note, report_syntax_failures,
};
use crate::molecules::content_layout as layout;
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gitvane_core::issue_intake::{IssueCursor, IssueScope};
use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{
    App, AsyncApp, ClickEvent, Context, Deferred, DispatchPhase, Entity, EventEmitter, FocusHandle,
    KeyDownEvent, ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollEvent, ScrollHandle, SharedString,
    Subscription, WeakEntity, Window, canvas, div, point, px,
};
use review_analysis::line_naming;
use shared_types::FitTarget;

use shared_errors::{CredentialStoreUnavailableReason, Error, ReviewCaptureRejection};
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use workspace_runtime::agent_author::PullRequestRef;
use workspace_runtime::pull_request_snapshot::SnapshotPriority;
use workspace_runtime::pull_request_sync_coordinator::SyncEvent;

use crate::atoms::{ActionHandler, RunOpen};
use crate::atoms::{
    ButtonKind, RangeAction, action_click, action_press_if, button, flow_width_px, jump_to_row,
    keep_top, muted_text, resize_list, reveal_row, scrolled_rows, split_pane_handle,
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
use crate::jobs::{BackgroundJobs, JobOutcome, settle, track, track_routine, tracked_view};
use crate::managed::ManagedBackend;
use crate::model::FitAsk;
use crate::model::RepositoryPullRequestsAction;
use crate::model::{
    BlameCommit, BlameModel, CanvasBounds, CardTarget, CheckLog, CiInsightsBody, CommentRef,
    CommentTarget, CommitCard, ComposerSurface, ConstellationSession, DependencyInsightsModel,
    DependencySettled, DiffEffect, DiffLayout, DiffModel, DraftComposer, DraftRecoveryAction,
    FitRow, HeldComposes, InspectionRequest, LfsDownloadTarget, LineAnchor, LineRange,
    LoadedReview, LogSubject, MarkChange, OwnershipEffect, OwnershipGapsModel, PendingRow,
    PrCommits, PreviewFile, PreviewRuntimeState, ProviderReviewModel, PullRequestBarAction,
    PullRequestBarEffect, PullRequestBarState, PullRequestBarView, PullRequestCommand,
    RangeGesture, RangeSource, Rect, ReviewCheck, ReviewDrafts, ReviewGroups, ReviewIntent,
    ReviewMode, ReviewPanes, ReviewRow, ReviewRuns, ReviewRunsIntent, ReviewSideTab,
    ReviewStackNav, ReviewTarget, ReviewVerdict, SharedReviewFeed, SplitDrag, SplitSide,
    StatusEffect, SubmitRoute, ThreadCompose, ThreadComposeKind, ThreadWrite, UnsavedWork,
    WriteKey, canvas_centre, failure_detail, files_failure_reportable, node_file,
    ownership_window_start, patch_download_name, prepare_files, read_files, refused, review_waits,
    split_status_diagnostics, thread_slot, unsent_review,
};
use crate::model::{
    CardHunk, CardNote, CardRows, CardThread, CommentPrompt, GroupFile, ReviewAvailability,
    ReviewThread, ReviewThreadsStatus, ThreadListIntent,
};
use crate::model::{NoteAction, announce_review_change, note_markers};
use crate::molecules::{
    DialogFocus, DraftEditor, DraftEditorExtra, GapAction, IssueClick, IssueOpen, TicketLinks,
    TitleLinks, draft_editor, hovercard_host, keyed_hover, preview_runtime_hovercard,
};
use crate::organisms::{AgentMarkers, CardReview, ReviewNotes, ThreadAction, ThreadIntent};
use crate::organisms::{
    BlameTools, CanvasAction, CanvasHandler, CardHover, CheckLogModal, CloseAction, CommitList,
    ComposerBuilder, DependencyLens, DetailPlacement, DiffViewer, FocusAction, HunkAction,
    HunkStepAction, LayoutAction, LfsDownloadAction, NodeCanvas, PendingEdit, PullRequestDetail,
    RepositoryPullRequestsHandler, RerunUi, ReviewAction, ReviewFitList, ReviewGutters,
    ReviewHandler, ReviewMarkControl, ReviewSide, ReviewSubmitDialog, ReviewWorkspace,
    VerdictControl, check_log_modal, diff_viewer, discard_confirmation, node_canvas,
    pull_request_detail, pull_request_detail_loading, revert_hunk_action, review_fit_list,
    review_preview_dock, review_submit_dialog, review_workspace, stack_modal, step_hunk,
    unsent_confirmation,
};
use crate::picker::picked_save_path;
use crate::runtime::review_hotspots::LinkedRepository;
use crate::runtime::{RepositoryRuntime, ReviewStream, RuntimeFuture, on_keychain_answer};
use crate::shortcuts::{
    REVIEW_NEXT_PULL_REQUEST_ID, REVIEW_PREVIOUS_PULL_REQUEST_ID, ShortcutRegistry,
};
use crate::theme;
use crate::views::check_log_pane::{CheckJump, CheckLogHost, CheckLogPane};
use crate::views::diff_images::DiffMediaHost;
use crate::views::fit_host::FitHost;
use crate::views::pane_persistence::{PanePersistence, split_drag_host};
use crate::views::{
    BlameCardParts, BlameHost, RepositoryView, dependency_card_host, dependency_token_hover,
    drive_hover_card, open_external, pull_request_command_work, spawn_ci_insights,
    spawn_merge_options, spawn_pull_request_command, spawn_reviewer_search, spawn_sent_drafts,
    spawn_token_releases,
};
use providers::review_capture::GITHUB_REVIEW_FILES_PAGE_CEILING;
use review_analysis::WalkUnit;
use shared_types::provider::{
    ProviderCheck, ProviderJobLog, ProviderPullRequestAction, ProviderPullRequestActionRequest,
    ProviderRepository, ProviderReviewSubmit,
};
use shared_types::{
    AgentRunId, DiffLine, DiffSide, DiffTarget, ReviewAnalysisScope, ReviewNodeId,
    ReviewRepositoryProgress,
};
use tokio::sync::{broadcast, mpsc, watch};

const REVIEW_DIAGNOSTICS_GROUP: &str = "review-diagnostics:";
const REVIEW_STATUS_DIAGNOSTICS_GROUP: &str = "review-status-diagnostics:";
const REVIEW_DEPENDENCIES_GROUP: &str = "review-dependencies:";
const REVIEW_FILES_CAPPED_GROUP: &str = "review-files-capped:";
const REVIEW_COMMENTS_CAPPED_GROUP: &str = "review-comments-capped:";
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

pub enum ReviewEvent {
    Closed,
    Cleared,
    Kept,
    Discarded,
    OpenRepository,
    OpenReview(ReviewTarget),
    StepReview(ReviewTarget),
    OpenPreview { common: PathBuf, number: u64 },
    OpenAgentRun { run: AgentRunId, thread: Option<shared_types::agent_bus::BusThreadId> },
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
    Line(String, DiffSide, u32),
    Thread(Arc<ReviewThread>),
}

pub struct ReviewView {
    runtime: RepositoryRuntime,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    model: ProviderReviewModel,
    commits: PrCommits,
    before_commit: Option<commits::ReviewPlace>,
    commit_scroll: ScrollHandle,
    commit_focus: FocusHandle,
    drafts: ReviewDrafts,
    thread_compose: Option<ThreadCompose>,
    held_composes: HeldComposes,
    confirming_pending_delete: bool,
    confirming_discard: bool,
    text_editor: PullRequestTextEditor,
    leaving: bool,
    given_up_texts: Vec<String>,
    threads_writing: HashSet<WriteKey>,
    scroll: ScrollHandle,
    submit_scroll: ScrollHandle,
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
    blocked: Option<CredentialStoreUnavailableReason>,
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
    fit_scroll: ScrollHandle,
    fit_ask: Option<FitAsk>,
    fit_consent_focus: FocusHandle,
    fit_consent_scroll: ScrollHandle,
    analysis: Option<ReviewIntent>,
    analysis_groups: ReviewGroups,
    stack: ReviewStackNav,
    stack_open: bool,
    stack_focus: DialogFocus,
    agent_runs: ReviewRuns,
    ownership: OwnershipGapsModel,
    ownership_subscription: Option<crate::runtime::index_ready::IndexSubscription>,
    saving_marks: bool,
    check_log: CheckLogPane<ReviewCheck>,
    ci: Option<CiInsightsBody>,
    ci_generation: u64,
    preview_runtime: PreviewRuntimeState,
    preview_card: CommitCard,
    install_confirm: bool,
    lfs_consent: Option<crate::organisms::LfsConsent>,
    bar: PullRequestBarState,
    repository: Option<WeakEntity<RepositoryView>>,
    repository_watch: Option<Subscription>,
    preflight_watch: Option<Subscription>,
    dependencies: DependencyInsightsModel,
    dependency_card: CommitCard,
    blame: BlameModel,
    blame_card: CommitCard,
    files_settled: bool,
    reloaded_head: Option<String>,
    snapshot_key: Option<PullRequestSnapshotKey>,
    checks_opening: Option<u64>,
    notes: Option<LoadedReview>,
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
            push_note(&self.messages, copy::BLAME_NEEDS_REPOSITORY.as_str(), None, cx);
            return;
        };
        let generation = request.generation;
        let loading = self.runtime.file_blame(path, request);
        self.spawn_tracked(
            copy::JOB_LOADING_BLAME.as_str(),
            loading,
            cx,
            move |view, outcome, cx| view.apply_blame(generation, outcome, cx),
        );
    }

    fn blame_card_parts(&self, commit: &BlameCommit, _: &mut Context<Self>) -> BlameCardParts<'_> {
        BlameCardParts::without_issues(self.model.picture_of(&commit.email))
    }
}

impl EventEmitter<ReviewEvent> for ReviewView {}

impl FitHost for ReviewView {
    fn fit_ask(&self) -> Option<&FitAsk> {
        self.fit_ask.as_ref()
    }

    fn fit_ask_mut(&mut self) -> Option<&mut FitAsk> {
        self.fit_ask.as_mut()
    }

    fn fit_backend(&self, cx: &App) -> Option<ManagedBackend> {
        self.repository.as_ref()?.upgrade()?.read(cx).managed_backend()
    }

    fn fit_change(&self) -> Option<(PathBuf, FitTarget)> {
        let path = self.linked.as_ref()?.path.clone();
        let base = self.model.shown_base()?.to_owned();
        Some((path, FitTarget::Commits { base, head: self.current_head()? }))
    }

    fn fit_messages(&self) -> Entity<MessageCentre> {
        self.messages.clone()
    }

    fn fit_spawn<T: 'static>(
        &self,
        label: Option<&'static str>,
        work: impl std::future::Future<Output = shared_errors::Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, shared_errors::Result<T>, &mut Context<Self>) + 'static,
    ) {
        self.spawn_tracked(label, work, cx, apply);
    }

    fn fit_close(&mut self) {
        self.fit_ask = None;
    }

    fn open_fit_place(&mut self, path: String, line: u32, cx: &mut Context<Self>) {
        self.open_in_files(&path, Some((DiffSide::New, line)), cx);
    }
}

tracked_view!(ReviewView);
split_drag_host!(ReviewView);

impl PullRequestTextHost for ReviewView {
    fn text_editor(&mut self) -> &mut PullRequestTextEditor {
        &mut self.text_editor
    }

    fn text_jobs(&self) -> (Entity<BackgroundJobs>, Entity<MessageCentre>) {
        (self.jobs.clone(), self.messages.clone())
    }

    fn text_saved(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
    }
}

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
                [
                    copy::REVIEW_PANES_RESTORE_FAILED.as_str(),
                    copy::REVIEW_PANES_SAVE_FAILED.as_str(),
                ],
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
            commits: PrCommits::default(),
            before_commit: None,
            commit_scroll: ScrollHandle::new(),
            commit_focus: cx.focus_handle().tab_stop(true),
            drafts: ReviewDrafts::default(),
            thread_compose: None,
            held_composes: HeldComposes::default(),
            confirming_pending_delete: false,
            confirming_discard: false,
            text_editor: PullRequestTextEditor::new(cx),
            leaving: false,
            given_up_texts: Vec::new(),
            threads_writing: HashSet::new(),
            scroll: ScrollHandle::new(),
            submit_scroll: ScrollHandle::new(),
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
            blocked: None,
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
            fit_scroll: ScrollHandle::new(),
            fit_ask: None,
            fit_consent_focus: cx.focus_handle(),
            fit_consent_scroll: ScrollHandle::new(),
            analysis: None,
            analysis_groups: ReviewGroups::default(),
            stack: ReviewStackNav::default(),
            stack_open: false,
            stack_focus: DialogFocus::new(cx),
            agent_runs: ReviewRuns::default(),
            ownership: OwnershipGapsModel::default(),
            ownership_subscription: None,
            saving_marks: false,
            check_log: CheckLogPane::new(cx.focus_handle()),
            ci: None,
            ci_generation: 0,
            preview_runtime: PreviewRuntimeState::default(),
            preview_card: CommitCard::default(),
            install_confirm: false,
            lfs_consent: None,
            bar: PullRequestBarState::default(),
            repository: None,
            repository_watch: None,
            preflight_watch: None,
            dependencies: DependencyInsightsModel::default(),
            dependency_card: CommitCard::default(),
            blame: BlameModel::default(),
            blame_card: CommitCard::default(),
            files_settled: false,
            reloaded_head: None,
            snapshot_key: None,
            checks_opening: None,
            notes: None,
        };
        if let Some(feed) = cx.try_global::<SharedReviewFeed>().map(|shared| shared.feed.clone()) {
            cx.observe(&feed, |view, _, cx| view.load_automatic_review(cx)).detach();
        }
        on_keychain_answer(cx, |view: &mut Self, cx| {
            if view.blocked.is_some() {
                view.load(cx);
            }
        });
        cx.on_release(|view, cx| {
            if let Some(key) = view.snapshot_key.take() {
                view.close_snapshot_stream(&key, cx);
            }
            let number = view.model.target().number;
            if let Some(repository) = view.repository.as_ref().and_then(WeakEntity::upgrade) {
                let host = repository.read(cx).preview_host.clone();
                host.update(cx, |host, cx| host.leave_preview(number, cx));
            }
        })
        .detach();
        if let Some(repository) = repository {
            view.attach_repository(repository, cx);
        }
        view.load(cx);
        view.load_viewer(cx);
        view.load_constellation(cx);
        view.probe_preview_runtime(cx);
        view
    }

    pub(crate) fn refresh_cached_target(&mut self, target: ReviewTarget, cx: &mut Context<Self>) {
        self.load_waiting(cx);
        self.model.refresh_cached_target(target);
        cx.notify();
    }

    fn close_snapshot_stream(&self, key: &PullRequestSnapshotKey, cx: &mut App) {
        if let Err(error) = self.runtime.close_review_stream(key) {
            push_failure(&self.messages, copy::REVIEW_FILES_FAILED, &error, cx);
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
        push_failure(&self.messages, summary, error, cx);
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
        let window = scrolled_rows(
            &self.tree_scroll,
            self.model.rows().len(),
            theme::sized(theme::ROW_H_PX),
        );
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
            self.report(copy::REVIEW_DIFF_FAILED.as_str(), &error, cx);
        }
        self.constellation.extend_drawable(drawable);
    }

    fn report_diagnostics(
        &self,
        prefix: &str,
        summary: impl Into<Caption>,
        lines: &[String],
        cx: &mut Context<Self>,
    ) {
        let summary: Caption = summary.into();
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
                    (summary, lines),
                    None,
                    cx,
                );
            }
        });
    }

    fn report_checks_failure(&self, lines: &[String], cx: &mut Context<Self>) {
        let target = self.model.target();
        let group = format!("review-checks-failure:{}#{}", target.full_path, target.number);
        self.messages.update(cx, |messages, cx| {
            if lines.is_empty() {
                messages.dismiss_group(&group, cx);
            } else {
                messages.push_keyed_lines_in(
                    MessageKey::bare(group, MessageKind::PullRequestLoadFailed),
                    MessageSeverity::Error,
                    None,
                    (copy::REVIEW_CHECKS_LOAD_FAILED, lines),
                    None,
                    cx,
                );
            }
        });
    }

    fn load_viewer(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.provider_accounts();
        self.spawn_tracked(
            copy::JOB_LOADING_ACCOUNTS.as_str(),
            loading,
            cx,
            |view, outcome, cx| {
                match outcome {
                    Ok(loaded) => view.model.set_viewer(&loaded.accounts),
                    Err(error) => view.report(copy::ACCOUNTS_LOAD_FAILED.as_str(), &error, cx),
                }
                cx.notify();
            },
        );
    }

    fn load_review_hotspots(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let generation = self.model.generation();
        let loading = self.runtime.load_review_hotspots(path);
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_HOTSPOTS.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                if view.model.admits(generation)
                    && let Err(error) =
                        outcome.and_then(|hotspots| view.model.apply_hotspots(hotspots))
                {
                    view.report(copy::REVIEW_HOTSPOTS_LOAD_FAILED.as_str(), &error, cx);
                }
            },
        );
    }

    fn load_comments(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(copy::REVIEW_COMMENTS_FAILED.as_str(), cx) else {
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
                    view.report(copy::REVIEW_COMMENTS_FAILED.as_str(), &error, cx);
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
                        view.report(copy::REVIEW_COMMENTS_FAILED.as_str(), &error, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_COMMENTS.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                if let Ok(page) = &outcome
                    && page.unread_reviews > 0
                {
                    let line = copy::review_comments_capped(page.unread_reviews);
                    view.notice_once(REVIEW_COMMENTS_CAPPED_GROUP, line, cx);
                }
                match view.model.apply_comments(generation, outcome) {
                    Ok(refusals) => refusals
                        .into_iter()
                        .for_each(|(summary, refusal)| view.report(summary, &refusal, cx)),
                    Err(error) => view.report(copy::REVIEW_COMMENTS_FAILED.as_str(), &error, cx),
                }
            },
        );
    }

    fn load_stored_issues(&mut self, generation: u64, cx: &mut Context<Self>) {
        self.issue_read += 1;
        let read = self.issue_read;
        let loading = self.runtime.pull_request_issues(self.model.target().clone());
        self.spawn_model_tracked(
            copy::JOB_LOADING_REVIEW_ISSUES.as_str(),
            generation,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(keys) => {
                    if view.issue_read == read && view.issue_writes_pending == 0 {
                        view.model.apply_stored_issues(keys);
                    }
                }
                Err(error) => view.report(copy::REVIEW_ISSUES_LOAD_FAILED.as_str(), &error, cx),
            },
        );
    }

    fn load_issue_options(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            let error = Error::Validation { reason: copy::REVIEW_ISSUES_NOT_LINKED.to_owned() };
            self.report(copy::REVIEW_ISSUE_OPTIONS_LOAD_FAILED.as_str(), &error, cx);
            return;
        };
        let generation = self.model.generation();
        let loading = self.runtime.issue_listing(path, IssueScope::default(), IssueCursor::new());
        self.spawn_model_tracked(
            copy::JOB_LOADING_REVIEW_ISSUE_OPTIONS.as_str(),
            generation,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(listing) => {
                    if let Some(detail) = failure_detail(&listing.failures, &listing.connections) {
                        push_note(
                            &view.messages,
                            copy::REVIEW_ISSUE_OPTIONS_LOAD_FAILED,
                            Some(detail),
                            cx,
                        );
                    }
                    view.model.apply_issue_options(listing.issues);
                }
                Err(error) => {
                    view.report(copy::REVIEW_ISSUE_OPTIONS_LOAD_FAILED.as_str(), &error, cx)
                }
            },
        );
    }

    fn toggle_issue(&mut self, key: String, link: bool, cx: &mut Context<Self>) {
        let generation = self.model.generation();
        self.issue_writes_pending += 1;
        let saving = self.runtime.set_pull_request_issue(self.model.target().clone(), key, link);
        self.spawn_tracked(
            copy::JOB_SAVING_REVIEW_ISSUE.as_str(),
            saving,
            cx,
            move |view, outcome, cx| {
                view.issue_writes_pending = view.issue_writes_pending.saturating_sub(1);
                if let Err(error) = outcome
                    && view.model.admits(generation)
                {
                    view.report(copy::REVIEW_ISSUE_SAVE_FAILED.as_str(), &error, cx);
                }
                if view.issue_writes_pending == 0 {
                    let current = view.model.generation();
                    view.load_stored_issues(current, cx);
                }
            },
        );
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
                view.report(copy::REVIEW_MARKS_LOAD_FAILED.as_str(), &error, cx);
            }
        });
    }

    fn toggle_reviewed(&mut self, cx: &mut Context<Self>) {
        if self.commits.shown().is_some() {
            return;
        }
        match self.model.selected_mark_request() {
            Ok((scope, changes)) => {
                let advance = (self.model.selected_reviewed() == Some(false))
                    .then_some(self.model.selected())
                    .flatten()
                    .map(Advance::File);
                self.save_marks(scope, changes, advance, cx);
            }
            Err(error) => self.report(copy::REVIEW_MARK_FAILED.as_str(), &error, cx),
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
        self.spawn_tracked(
            copy::JOB_SAVING_REVIEW_MARK.as_str(),
            saving,
            cx,
            move |view, outcome, cx| {
                let mut reloading = false;
                if view.model.admits(generation) {
                    match outcome.and_then(|marks| view.model.apply_mark_set(&marks)) {
                        Ok(()) => view.advance_after_mark(advance, cx),
                        Err(error) => {
                            view.report(copy::REVIEW_MARK_FAILED.as_str(), &error, cx);
                            view.load_review_marks(true, cx);
                            reloading = true;
                        }
                    }
                }
                view.saving_marks = reloading;
            },
        );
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
        self.follow_fit(cx);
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
                                view.report(copy::CONSTELLATION_LOAD_FAILED.as_str(), &error, cx);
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
        let permitted = match &self.check_log.detail.0 {
            Some((_, log)) => log.is_some() && log_only,
            None => !log_only && (self.mode == ReviewMode::Constellation || !canvas_only),
        };
        let merge_bar_hidden = matches!(action, ReviewAction::Merge | ReviewAction::AutoMerge)
            && (self.mode != ReviewMode::Files || self.model.side_tab != ReviewSideTab::Overview);
        let loaded_only = matches!(
            action,
            ReviewAction::OpenConversationComment
                | ReviewAction::SetVerdictMenu(true)
                | ReviewAction::Merge
                | ReviewAction::AutoMerge
        );
        let rerun_dismissal = matches!(action, ReviewAction::CancelRerunCheckJob);
        let mark_hidden = matches!(action, ReviewAction::MarkRead)
            && (self.commits.shown().is_some() || self.mode == ReviewMode::Fit);
        self.thread_compose.is_none()
            && !mark_hidden
            && (!self.drafts.editing() || (rerun_dismissal && self.drafts.composer().is_none()))
            && self.model.form.verdict().is_none()
            && permitted
            && !merge_bar_hidden
            && (!loaded_only || self.model.availability() == ReviewAvailability::Ready)
    }

    fn set_mode(&mut self, mode: ReviewMode, cx: &mut Context<Self>) {
        if mode == self.mode || self.draft_saving() {
            return;
        }
        if mode != ReviewMode::Files {
            self.leave_commit();
        }
        self.keep_draft_composer(cx);
        self.dismiss_ticket(cx);
        self.mode = mode;
        self.follow_fit(cx);
        cx.notify();
    }

    fn follow_fit(&mut self, cx: &mut Context<Self>) {
        let head = self.current_head();
        if self.fit_ask.as_ref().is_some_and(|ask| Some(&ask.head_oid) != head.as_ref()) {
            self.fit_ask = None;
        }
        if self.mode == ReviewMode::Fit
            && self.fit_ask.is_none()
            && let Some(head) = head
        {
            self.fit_ask = Some(FitAsk::new(head));
            self.load_saved_fit(cx);
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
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
            ReviewMode::Fit => {
                self.constellation.step(delta);
                self.reveal_fit_selection();
            }
        }
    }

    fn reveal_fit_selection(&self) {
        let (Some(constellation), Some(unit)) =
            (self.constellation.constellation(), self.constellation.selected())
        else {
            return;
        };
        let rows = constellation.fit_rows();
        if let Some(row) = rows.iter().position(|row| *row == FitRow::Part(unit)) {
            reveal_row(&self.fit_scroll, row, theme::sized(theme::ROW_H_PX));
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
            CanvasAction::OpenUse { unit, name } => self.open_unit_use(unit, name.as_deref(), cx),
            CanvasAction::Delete => {}
        }
        cx.notify();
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
        self.keep_draft_composer(cx);
        self.dismiss_ticket(cx);
        self.pending_jump = None;
        if self.commits.shown().is_none() {
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        } else if let Some(place) = self.before_commit.as_mut() {
            place.forget_diff_offset();
        }
        match self.model.select(index) {
            Ok(_) => self.load_local_diff(cx),
            Err(error) => self.report(copy::REVIEW_DIFF_FAILED.as_str(), &error, cx),
        }
        self.follow_selection(cx);
    }

    fn follow_selection(&mut self, cx: &mut Context<Self>) {
        self.share_reviewed_files(cx);
        if let Some(key) = &self.snapshot_key
            && let Err(error) = self.runtime.update_review_priority(key, self.snapshot_priority())
        {
            self.report(copy::REVIEW_DIFF_FAILED.as_str(), &error, cx);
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
        let reading = self.runtime.dependency_summary(path, load.head, load.base, load.paths);
        self.spawn_tracked(
            copy::JOB_LOADING_DEPENDENCIES.as_str(),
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
                        view.report(copy::DEPENDENCY_FAILED.as_str(), &error, cx)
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

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(commit) = self.commits.shown() {
            if let Some(index) = commit.step(delta) {
                self.select_commit_file(index, cx);
            }
            return;
        }
        if let Some(index) = self.model.file_step(delta) {
            self.select(index, cx);
        }
    }

    fn step_hunk(&mut self, forward: bool, cx: &mut Context<Self>) {
        step_hunk(self.shown_diff(), &self.scroll, forward);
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
        self.model.side_tab = ReviewSideTab::Threads;
        let hidden = self
            .model
            .threads()
            .get(index)
            .is_some_and(|thread| !self.model.diff.thread_ui().shows(thread));
        if hidden {
            self.model.diff.list_threads(ThreadListIntent::ClearFilters);
        }
        if let Some(slot) = thread_slot(
            self.model.threads(),
            self.model.diff.thread_ui(),
            index,
            self.model.pending_review().is_some(),
        ) {
            if self.side_list.item_count() <= slot {
                resize_list(&self.side_list, slot + 1, theme::REVIEW_THREAD_MIN_HEIGHT_PX);
            }
            self.side_list.scroll_to(ListOffset { item_ix: slot, offset_in_item: px(0.0) });
        }
    }

    fn reveal_thread(&mut self, index: usize, cx: &mut Context<Self>) {
        self.leave_commit();
        if self.mode == ReviewMode::Fit {
            self.mode = ReviewMode::Files;
        }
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
            self.keep_draft_composer(cx);
        }
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        let selected = self.model.selected();
        match self.model.reveal_thread(index) {
            Ok(row) => {
                if let Some(row) = row {
                    let heights = self.model.diff.row_heights(flow_width_px(&self.scroll));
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
            Err(error) => self.report(copy::REVIEW_THREAD_REVEAL_FAILED.as_str(), &error, cx),
        }
    }

    fn thread_intent(&mut self, intent: ThreadIntent, cx: &mut Context<Self>) {
        match intent {
            ThreadIntent::Toggle(id) => self.model.diff.toggle_thread(id),
            ThreadIntent::ShowFull(id) => {
                self.model.diff.expand_thread(id);
                self.show_thread_in_side_pane(id);
            }
            ThreadIntent::Expand(at) => self.model.diff.toggle_minimized(at.thread, at.comment),
            ThreadIntent::Ask(at, kind) => {
                self.model.diff.ask_comment(at.thread, CommentPrompt { comment: at.comment, kind })
            }
            ThreadIntent::Dismiss => self.model.diff.dismiss_prompt(),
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
                self.model.diff.dismiss_prompt();
                self.write_thread(ThreadWrite::React(at, reaction), cx)
            }
            ThreadIntent::Delete(at) => self.write_thread(ThreadWrite::Delete(at), cx),
            ThreadIntent::Minimize(at, classifier) => {
                self.write_thread(ThreadWrite::Minimize(at, classifier), cx)
            }
            ThreadIntent::SendToAgent(at) => self.bridge_comment_to_agent(at, cx),
            ThreadIntent::OpenAgentThread(at) => match self.model.agent_bridge_fields(at) {
                Ok((_, id, ..)) => {
                    let destination =
                        self.model.diff.thread_ui().agent_thread(&id).and_then(|bridge| {
                            Some((bridge, bridge.receiving_run?, self.linked.as_ref()?))
                        });
                    match destination {
                        Some((bridge, run, _)) => cx.emit(ReviewEvent::OpenAgentRun {
                            run,
                            thread: Some(bridge.thread_id.clone()),
                        }),
                        None => self.report(
                            copy::REVIEW_RUN_OPEN_FAILED.as_str(),
                            &Error::Validation {
                                reason: copy::REVIEW_AGENT_THREAD_UNAVAILABLE.to_owned(),
                            },
                            cx,
                        ),
                    }
                }
                Err(error) => self.report(copy::REVIEW_RUN_OPEN_FAILED.as_str(), &error, cx),
            },
        }
        cx.notify();
    }

    fn open_in_files(&mut self, path: &str, line: Option<(DiffSide, u32)>, cx: &mut Context<Self>) {
        let Some(index) = self.model.file_index(path) else {
            let error = Error::Validation { reason: copy::review_thread_file_missing(path) };
            return self.report(copy::REVIEW_DIFF_FAILED.as_str(), &error, cx);
        };
        self.leave_commit();
        self.set_mode(ReviewMode::Files, cx);
        self.select(index, cx);
        self.pending_jump = line.map(|(side, line)| PendingJump::Line(path.to_owned(), side, line));
        if self.linked.is_none() || self.model.local_diff_request().is_none() {
            self.apply_pending_jump();
        }
        cx.notify();
    }

    fn apply_pending_jump(&mut self) {
        let row = match &self.pending_jump {
            Some(PendingJump::Line(path, side, line)) => {
                self.model.diff.reveal_line(path, *side, *line)
            }
            Some(PendingJump::Thread(thread)) => {
                let index = self.model.threads().iter().position(|known| known.same_thread(thread));
                index.and_then(|index| self.model.diff.thread_row(index))
            }
            None => return,
        };
        if let Some(row) = row {
            let heights = self.model.diff.row_heights(flow_width_px(&self.scroll));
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
            self.open_in_files(&path, line.map(|line| (DiffSide::New, line)), cx);
        }
    }

    fn open_unit_use(&mut self, unit: usize, name: Option<&str>, cx: &mut Context<Self>) {
        let Some(node) =
            self.constellation.constellation().and_then(|found| found.nodes().get(unit))
        else {
            return;
        };
        let path = node.path.clone();
        let used = name.and_then(|name| {
            let lines = self.model.hunk_lines(&node.path, node.lines)?;
            let numbered =
                lines.iter().filter_map(|line| Some((line.new_lineno?, line.content.as_str())));
            line_naming(numbered, name)
        });
        let line = used.or(node.lines.map(|(first, _)| first));
        self.open_in_files(&path, line.map(|line| (DiffSide::New, line)), cx);
    }

    fn scope_tree(&mut self, scope: Option<HashSet<String>>, cx: &mut Context<Self>) {
        if let Err(error) = self.model.set_scope(scope) {
            self.report(copy::REVIEW_DIFF_FAILED.as_str(), &error, cx);
        }
        self.tree_scroll.set_offset(point(px(0.0), px(0.0)));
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
            view.model.set_issue_prefixes(repository.read(cx).shared_issue_binding().0);
            if repository
                .read(cx)
                .preview_host
                .read(cx)
                .needs_reviewed_files(view.model.target().number)
            {
                view.share_reviewed_files(cx);
            }
            cx.notify();
        }));
        self.model.set_issue_prefixes(repository.read(cx).shared_issue_binding().0);
        let host = repository.read(cx).preview_host.clone();
        self.preflight_watch =
            Some(cx.subscribe(&host, |view, _, _: &PreviewPreflightRefreshed, cx| {
                view.probe_preview_runtime(cx)
            }));
        self.repository = Some(repository.downgrade());
        self.share_reviewed_files(cx);
        cx.notify();
    }

    fn share_reviewed_files(&self, cx: &mut Context<Self>) {
        let number = self.model.target().number;
        if let Some(repository) = self.repository.as_ref().and_then(WeakEntity::upgrade)
            && repository.read(cx).preview_host.read(cx).previews(number)
        {
            let files: Vec<PreviewFile> =
                self.model.files().iter().map(PreviewFile::from).collect();
            let selected = self.model.selected_file().map(PreviewFile::from);
            let host = repository.read(cx).preview_host.clone();
            host.update(cx, |host, cx| host.set_reviewed_files(files, selected, cx));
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
        self.spawn_tracked(
            copy::REVIEW_PREVIEW_PROBING.as_str(),
            probing,
            cx,
            |view, outcome, cx| {
                view.preview_card.dismiss();
                view.preview_runtime = match outcome {
                    Ok(reasons) => match reasons.first() {
                        None => PreviewRuntimeState::Available,
                        Some(reason) => PreviewRuntimeState::Blocked(*reason),
                    },
                    Err(error) => {
                        view.report(copy::REVIEW_PREVIEW_PROBE_FAILED.as_str(), &error, cx);
                        PreviewRuntimeState::ProbeFailed
                    }
                };
                cx.notify();
            },
        );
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
            copy::REVIEW_PREVIEW_RUNTIME_INSTALLING.as_str(),
            installing,
            cx,
            |view, outcome, cx| match outcome {
                Ok(()) => view.probe_preview_runtime(cx),
                Err(error) => {
                    view.report(copy::REVIEW_PREVIEW_INSTALL_FAILED.as_str(), &error, cx);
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
                    view.report(copy::REVIEW_PATCH_EXPORT_FAILED.as_str(), &error, cx)
                });
            }
        })
        .detach();
    }

    fn open_provider(&self, cx: &mut Context<Self>) {
        let url = self.model.request().map(|request| request.web_url.clone());
        open_external(Ok(url), copy::REVIEW_OPEN_FAILED.as_str(), &self.messages, None, cx);
    }

    fn set_split_width(&mut self, side: SplitSide, width: f32, cx: &mut Context<Self>) {
        self.panes.update(cx, |panes, _| panes.layout_mut(side).width = width);
    }

    fn range_row_at(&self, position: Point<Pixels>) -> usize {
        let heights = self.model.diff.row_heights(flow_width_px(&self.scroll));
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
        if !self.model.diff.range_held() {
            return;
        }
        let scrolled = self.autoscroll_range(position);
        let row = self.range_row_at(position);
        if self.model.diff.extend_range_to_row(row) || scrolled {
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
        self.model.diff.abandon_range();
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
            self.model.diff.row_heights(flow_width_px(&self.scroll)).deepest_offset(viewport);
        let offset = self.scroll.offset();
        let next = (f32::from(offset.y) + step).clamp(-deepest, 0.0);
        self.scroll.set_offset(point(offset.x, px(next)));
        next != f32::from(offset.y)
    }

    fn finish_pointer(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.model.diff.range_held() {
            self.autoscroll_at = None;
            let row = self.range_row_at(position);
            let target = self.model.diff.finish_range_at_row(row);
            self.model.diff.abandon_range();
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

    fn save_panes(&mut self, cx: &mut Context<Self>) {
        let panes = self.panes.read(cx);
        let saved = store::SavedPaneWidths { nav: panes.tree().width, detail: panes.side().width };
        self.pane_persistence.save(saved, cx);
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
                    && self.linked.is_some()
                {
                    cx.emit(ReviewEvent::OpenAgentRun { run, thread: None });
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
                    copy_to_clipboard(
                        request.head_oid.clone(),
                        copy::COPIED_COMMIT_ID.as_str(),
                        cx,
                    );
                }
            }
            ReviewAction::CopyLink => {
                if let Some(request) = self.model.request() {
                    copy_to_clipboard(request.web_url.clone(), copy::COPIED_LINK.as_str(), cx);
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
            ReviewAction::SelectFile(index) if self.commits.shown().is_some() => {
                self.select_commit_file(index, cx)
            }
            ReviewAction::SelectFile(index) => self.select(index, cx),
            ReviewAction::ShowCommit(index) => self.open_commit(index, cx),
            ReviewAction::OpenCursorCommit => {
                if let Some(index) = self.commits.cursor() {
                    self.open_commit(index, cx);
                }
            }
            ReviewAction::MoveCommitCursor(delta) => self.move_commit_cursor(delta, cx),
            ReviewAction::StepCommit(delta) => self.step_commit(delta, cx),
            ReviewAction::ShowAllChanges => {
                if !self.refuse_commit_switch(cx) {
                    self.show_all_changes(cx);
                }
            }
            ReviewAction::ToggleDirectory(path) => {
                let toggled = match self.commits.shown_mut() {
                    Some(commit) => commit.toggle_directory(&path),
                    None => self.model.toggle_directory(&path),
                };
                if let Err(error) = toggled {
                    self.report(copy::REVIEW_DIFF_FAILED.as_str(), &error, cx);
                }
            }
            ReviewAction::PreviousFile => self.step_selection(-1, cx),
            ReviewAction::NextFile => self.step_selection(1, cx),
            ReviewAction::SetMode(mode) => self.set_mode(mode, cx),
            ReviewAction::DiffHunk { forward } => self.step_hunk(forward, cx),
            ReviewAction::StepThread { forward } => {
                if let Some(index) = self.model.adjacent_unresolved(forward) {
                    self.reveal_thread(index, cx);
                }
                cx.notify();
            }
            ReviewAction::OpenSubmit(verdict) => {
                if !self.refuse_open_edit(copy::REVIEW_SUBMIT_FAILED.as_str(), cx)
                    && self.model.verdict_block(verdict).is_none()
                {
                    self.keep_draft_composer(cx);
                    self.model.form.open(verdict);
                    self.load_drafts(cx);
                }
            }
            ReviewAction::SubmitReview => {
                if !self.refuse_open_edit(copy::REVIEW_SUBMIT_FAILED.as_str(), cx) {
                    let behind =
                        self.current_head().is_some_and(|head| self.drafts.needs_placing(&head));
                    self.submit(cx);
                    if behind {
                        self.refresh(cx);
                    }
                }
            }
            ReviewAction::CancelSubmit => self.model.form.close(),
            ReviewAction::DismissReviewDialog => self.dismiss_review_dialog(cx),
            ReviewAction::DismissDraftComment => self.dismiss_draft_composer(cx),
            ReviewAction::DismissDraftEdit => self.drafts.hold_inline_edit(),
            ReviewAction::TypeBody(body) => self.type_body(body),
            ReviewAction::InsertSuggestion => self.insert_suggestion(cx),
            ReviewAction::Thread(intent) => self.thread_intent(intent, cx),
            ReviewAction::ThreadList(intent) => self.model.diff.list_threads(intent),
            ReviewAction::SubmitThreadCompose => self.submit_thread_compose(cx),
            ReviewAction::CancelThreadCompose => self.cancel_thread_compose(),
            ReviewAction::SelectSideTab(tab) => {
                self.model.side_tab = tab;
                if tab == ReviewSideTab::Checks {
                    self.load_ci(cx);
                }
                if tab == ReviewSideTab::Commits {
                    self.load_commits(cx);
                } else {
                    self.show_all_changes(cx);
                }
            }
            ReviewAction::OpenCheck(check) => match check.log_job() {
                Some(job_id) => self.open_check(job_id, CheckJump::AtTop, cx),
                None => self.show_check(*check, CheckJump::AtTop, cx),
            },
            ReviewAction::JumpToCheckError(job_id) => {
                self.open_check(&job_id, CheckJump::FirstError, cx)
            }
            action @ (ReviewAction::CloseCheckLog
            | ReviewAction::CopyCheckLog
            | ReviewAction::OpenCheckUrl(_)
            | ReviewAction::OpenCheckLogFind
            | ReviewAction::CloseCheckLogFind
            | ReviewAction::NextCheckLogError
            | ReviewAction::PreviousCheckLogError
            | ReviewAction::ToggleCheckLogWrap
            | ReviewAction::ToggleCheckLogTimestamps
            | ReviewAction::CollapseCheckLogGroups(_)
            | ReviewAction::ToggleCheckLogGroup(_)
            | ReviewAction::ToggleCheckLogStep(_)
            | ReviewAction::SelectCheckLogEntry(_)) => {
                if action == ReviewAction::CloseCheckLog {
                    self.model.cancel_rerun_confirm();
                }
                self.check_log_action(action, cx);
            }
            ReviewAction::RerunCheckJob(job_id) => self.model.ask_rerun(job_id),
            ReviewAction::ConfirmRerunCheckJob => self.rerun_check_job(cx),
            ReviewAction::CancelRerunCheckJob => {
                self.model.cancel_rerun_confirm();
            }
            ReviewAction::SaveDraftComment => self.save_draft_comment(false, cx),
            ReviewAction::DiscardUnsentText => {
                self.confirming_discard = false;
                self.given_up_texts = self.typed_texts();
                cx.emit(ReviewEvent::Discarded);
                cx.notify();
            }
            ReviewAction::KeepUnsentText => {
                self.confirming_discard = false;
                cx.emit(ReviewEvent::Kept);
            }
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
            ReviewAction::RetrySignIn => self.retry_sign_in(cx),
            ReviewAction::BeginDraftEdit(index) => self.drafts.begin_inline_edit(index),
            ReviewAction::TypeDraftEdit(buffer) => self.drafts.set_inline_buffer(buffer),
            ReviewAction::CancelDraftEdit => self.drafts.cancel_inline_edit(),
            ReviewAction::DeleteDraftComment(index) => self.delete_draft_comment(index, cx),
            ReviewAction::ToggleDraftOnFile(index) => self.drafts.toggle_on_file(index),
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
                        self.report(copy::REVIEW_STACK_NAVIGATION_FAILED.as_str(), &error, cx);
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
            ReviewAction::OpenSection { path, line } => {
                self.open_in_files(&path, line.map(|line| (DiffSide::New, line)), cx)
            }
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
