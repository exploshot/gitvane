use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequestFilter, DashboardPullRequestRow, DashboardPullRequests, HiddenByFilter,
    dashboard_default_filter,
};
use gitvane_core::pr_fact_refresh::{PrFactRefreshEvent, PrFactRefreshOutcome};
use gitvane_core::pull_request_deferrals::PullRequestDeferral;
use gitvane_core::pull_request_teams::ConnectionViewerTeams;
use gpui::prelude::*;
use gpui::{
    AnyElement, AnyView, App, AsyncApp, ClickEvent, ClipboardItem, Context, Empty, Entity,
    EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollHandle, SharedString,
    StyleRefinement, Task, WeakEntity, Window, div,
};
use shared_errors::{Error, Result};
use shared_types::ViewerTeams;
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::provider::ProviderKind;
use shared_types::pull_request_inbox::PrInboxFilter;
use store::SavedPaneWidths;
use tokio::sync::mpsc::unbounded_channel;

use super::pull_request_text::{
    PullRequestTextEditor, PullRequestTextHost, edit_text_click, pull_request_text_view,
};
use crate::atoms::{
    ActionHandler, ClickHandler, SearchInput, SearchKey, TextEditHandler, search_key, search_state,
    split_gutter, split_pane_handle, typing_in_field,
};
use crate::copy;
use crate::element_ids::{PR_DETAIL_SPLIT_HANDLE_ID, PR_NAV_SPLIT_HANDLE_ID};
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{
    MessageCentre, MessageKey, MessageKind, MessageSeverity, PR_SWEEP_GROUP, deliver_from_task,
    failure_detail,
};
use crate::model::TextTarget;
use crate::model::{
    AskAction, AskField, CanvasBounds, CardMove, CiInsightsBody, ContextItem, ConversationComment,
    DeferPrompt, Deferrals, EscapeStep, LinkedIssueKeys, LocalPullRequestGroup, MergeShortcutKind,
    MultiplanAction, MultiplanChoice, MultiplanLoad, MultiplanTab, OutboxIntent, OutboxKey,
    OutboxList, PrFacet, PrListSort, PullRequestBarAction, PullRequestBarEffect,
    PullRequestBarState, PullRequestCardState, PullRequestCommand, PullRequestKey, PullRequestKeys,
    PullRequestNotice, PullRequestRowView, PullRequestStateFilter, PullRequestSummaryState,
    QuestionAction, QueueItem, Rect, RepositoryAction, RepositoryOfflineMarks,
    RepositoryPullRequestsAction, ReviewTarget, ReviewVerdict, ReviewerPool, SavedPullRequests,
    SourceState, SplitDrag, SplitLayout, SplitSide, StackKey, check_items, cursor_target,
    escape_step, filter_chips, has_failure_before, has_review_targets, local_pull_request_count,
    pull_request_notices, review_targets, row_has_outbox, stack_lead_of, sync_failure_detail,
    unix_millis,
};
use crate::molecules::{IssueClick, IssueOpen};
use crate::organisms::{
    BrowserGroup, CanvasHandler, ContextHost, DetailPlacement, MultiplanDetailHandlers,
    MultiplanHandlers, OutboxConflicts, PanelHandlers, PullRequestCentreHandlers,
    PullRequestDetail, PullRequestNavHandlers, PullRequestNavView, PullRequestRows,
    RepositoryPullRequestsHandler, SavedHandler, SavedMenuHandler, browser_groups, filter_popover,
    local_pull_requests_list, multiplan_detail, multiplan_view, pull_request_centre,
    pull_request_detail, pull_request_detail_empty, pull_request_detail_loading,
    pull_request_detail_pane, pull_request_list, pull_request_loading_card, pull_request_nav,
    pull_request_no_account, reveal_row, saved_forms,
};
use crate::pull_requests::{OfflineSet, PollHealth, PullRequestRuntime, now_seconds};
use crate::shortcuts::TAB_OWNER_CONTEXT;
use crate::theme;
use crate::views::pane_persistence::PanePersistence;
use crate::views::scoped_view::ScopedView;
use crate::views::{
    RepositoryView, SpacesView, load_when_settled, open_external, pull_request_command_work,
    spawn_ci_insights, spawn_conversation, spawn_merge_options, spawn_pull_request_command,
    spawn_reviewer_search, spawn_sent_drafts,
};
use gpui_base::v_flex;
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotOperation;

mod defer;
mod local;
mod multiplan;
mod saved;

pub use local::LocalPullRequestRequested;

pub struct AccountsRestored;

pub struct PullRequestsSynced;

pub struct OfflineStateChanged;

fn edit_multiplan(
    entity: Entity<PullRequestPanel>,
    apply: impl Fn(&mut MultiplanTab, String) + 'static,
) -> TextEditHandler {
    Box::new(move |text, _, cx| {
        entity.update(cx, |this, cx| {
            apply(&mut this.multiplan, text);
            if let Some(plan) = this.multiplan.approval_plan().map(str::to_owned) {
                this.share_typing(Some(&plan), cx);
            }
            cx.notify();
        })
    })
}

fn tap_multiplan(
    entity: Entity<PullRequestPanel>,
    apply: impl Fn(&mut MultiplanTab) + 'static,
) -> ClickHandler {
    Box::new(move |_, _, cx| {
        entity.update(cx, |this, cx| {
            apply(&mut this.multiplan);
            cx.notify();
        })
    })
}

fn on_value<T: Clone + 'static>(
    entity: Entity<PullRequestPanel>,
    value: T,
    apply: fn(&mut PullRequestPanel, T, &mut Context<PullRequestPanel>),
) -> ClickHandler {
    Box::new(move |_, _, cx| entity.update(cx, |this, cx| apply(this, value.clone(), cx)))
}

fn forward<A: 'static>(
    entity: Entity<PullRequestPanel>,
    apply: fn(&mut PullRequestPanel, A, &mut Context<PullRequestPanel>),
) -> ActionHandler<A> {
    Rc::new(move |action, cx| entity.update(cx, |this, cx| apply(this, action, cx)))
}

const REFRESH_GROUP_SEPARATOR: char = '\u{1f}';

fn notice_key(notice: &PullRequestNotice) -> MessageKey {
    MessageKey {
        code: Some(notice.identity()),
        ..MessageKey::bare(copy::PR_NOTICE_GROUP, MessageKind::PullRequestNotice)
    }
}

fn refresh_group(account: &str, repository: Option<&str>) -> String {
    match repository {
        Some(repository) => format!("{account}{REFRESH_GROUP_SEPARATOR}{repository}"),
        None => account.to_owned(),
    }
}

fn load_failure_key() -> MessageKey {
    MessageKey::bare(copy::PR_LOAD_GROUP, MessageKind::PullRequestLoadFailed)
}

pub struct PullRequestPanel {
    runtime: Arc<PullRequestRuntime>,
    list_keys: PullRequestKeys,
    messages: Entity<MessageCentre>,
    text_editor: PullRequestTextEditor,
    jobs: Entity<BackgroundJobs>,
    inbox_filter: PrInboxFilter,
    saved: SavedPullRequests,
    saved_dialog: crate::molecules::DialogFocus,
    saved_menu: ContextHost,
    saved_menu_items: Vec<(ContextItem, Option<SharedString>)>,
    header_menu: Option<PrFacet>,
    sort: PrListSort,
    state_filter: PullRequestStateFilter,
    focus: FocusHandle,
    pull_requests: Option<DashboardPullRequests>,
    viewer_teams: HashMap<String, ViewerTeams>,
    deferrals: Deferrals,
    show_deferred: bool,
    collapsed_stacks: HashSet<StackKey>,
    defer_prompt: Option<DeferPrompt>,
    defer_focus: FocusHandle,
    now_seconds: i64,
    check_queue: Vec<QueueItem>,
    filter: DashboardPullRequestFilter,
    state: PullRequestCardState,
    syncing: bool,
    sweep_queued: bool,
    generation: u64,
    loading_more: bool,
    sweep_pending: bool,
    announced_notices: Vec<MessageKey>,
    started_at: i64,
    multiplan: MultiplanTab,
    local_selected: bool,
    local_groups: Vec<LocalPullRequestGroup>,
    graph_bounds: CanvasBounds,
    rows_scope: Entity<ScopedView<Self>>,
    detail_scope: Entity<ScopedView<Self>>,
    spaces: Option<Entity<SpacesView>>,
    presence_scope: Entity<ScopedView<Self>>,
    graph_focus: FocusHandle,
    multiplan_generation: u64,
    review_open_generation: u64,
    query: String,
    search: Option<SearchInput>,
    nearby_search: Option<SearchInput>,
    selected: Option<String>,
    scroll: ScrollHandle,
    programme_scroll: ScrollHandle,
    detail: SplitLayout,
    nav: SplitLayout,
    drag: Option<SplitDrag>,
    pane_persistence: PanePersistence,
    selection_settle: Option<Task<()>>,
    bar: PullRequestBarState,
    ci: Option<CiInsightsBody>,
    conversation: Option<Vec<ConversationComment>>,
    stack: crate::model::ReviewStackNav,
    linked_issues: LinkedIssueKeys,
    offline: RepositoryOfflineMarks,
    offline_generation: u64,
    outbox: OutboxList,
    preview_host: Option<Entity<super::pull_request_preview::PullRequestPreviewHost>>,
    preview_watch: Option<gpui::Subscription>,
    preview_generation: u64,
    preview_lookup: Option<(String, Option<String>)>,
    preview_hint: PreviewHint,
}

enum PreviewHint {
    Looking,
    NotLocal,
    Failed,
}

impl PreviewHint {
    fn text(&self) -> &str {
        match self {
            Self::Looking => copy::PREVIEW_LOOKING,
            Self::NotLocal => copy::PREVIEW_NOT_LOCAL,
            Self::Failed => copy::PREVIEW_UNAVAILABLE,
        }
    }
}

#[derive(Clone, Copy)]
enum SearchTarget {
    Nearby,
    List,
}

impl PullRequestTextHost for PullRequestPanel {
    fn text_editor(&mut self) -> &mut PullRequestTextEditor {
        &mut self.text_editor
    }

    fn text_jobs(&self) -> (Entity<BackgroundJobs>, Entity<MessageCentre>) {
        (self.jobs.clone(), self.messages.clone())
    }

    fn text_saved(&mut self, cx: &mut Context<Self>) {
        self.reload(false, cx);
    }
}

impl PullRequestPanel {
    pub fn new(
        runtime: Arc<PullRequestRuntime>,
        messages: Entity<MessageCentre>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_global::<super::repository::OpenRepositories>(|_, cx| cx.notify()).detach();
        let panel = Self {
            runtime: Arc::clone(&runtime),
            messages: messages.clone(),
            jobs: cx.new(|_| BackgroundJobs::new()),
            inbox_filter: dashboard_default_filter(),
            saved: SavedPullRequests::default(),
            saved_dialog: crate::molecules::DialogFocus::new(cx),
            saved_menu: ContextHost::new(cx.focus_handle()),
            saved_menu_items: Vec::new(),
            header_menu: None,
            sort: PrListSort::default(),
            state_filter: PullRequestStateFilter::default(),
            focus: cx.focus_handle().tab_stop(true),
            pull_requests: None,
            text_editor: PullRequestTextEditor::new(cx),
            viewer_teams: HashMap::new(),
            deferrals: Deferrals::new(),
            show_deferred: false,
            collapsed_stacks: HashSet::new(),
            defer_prompt: None,
            defer_focus: cx.focus_handle(),
            now_seconds: 0,
            check_queue: Vec::new(),
            filter: DashboardPullRequestFilter::default(),
            state: PullRequestCardState::Loading,
            syncing: false,
            sweep_queued: false,
            generation: 0,
            loading_more: false,
            sweep_pending: false,
            announced_notices: Vec::new(),
            started_at: crate::model::times::epoch_seconds(std::time::SystemTime::now()),
            multiplan: MultiplanTab::default(),
            local_selected: false,
            local_groups: Vec::new(),
            graph_bounds: Rc::new(Cell::new(Rect::default())),
            rows_scope: ScopedView::new(&cx.entity(), &messages, Self::rows_scope, cx),
            spaces: None,
            detail_scope: ScopedView::new(&cx.entity(), &messages, Self::detail_scope, cx),
            presence_scope: ScopedView::new(&cx.entity(), &messages, Self::presence_scope, cx),
            graph_focus: cx.focus_handle(),
            multiplan_generation: 0,
            review_open_generation: 0,
            list_keys: PullRequestKeys::default(),
            query: String::new(),
            search: None,
            nearby_search: None,
            selected: None,
            scroll: ScrollHandle::new(),
            programme_scroll: ScrollHandle::new(),
            detail: SplitLayout::new(SplitSide::PullRequest),
            nav: SplitLayout::new(SplitSide::Sidebar),
            drag: None,
            selection_settle: None,
            pane_persistence: PanePersistence::new(
                runtime.pane_widths(),
                {
                    let runtime = runtime.clone();
                    move |widths| runtime.save_pane_widths(widths)
                },
                [copy::PR_PANES_RESTORE_FAILED, copy::PR_PANES_SAVE_FAILED],
                messages.clone(),
                |panel: &mut Self, saved, _| {
                    panel.nav = SplitLayout::restored(SplitSide::Sidebar, saved.nav);
                    panel.detail = SplitLayout::restored(SplitSide::PullRequest, saved.detail);
                },
                cx,
            ),
            bar: PullRequestBarState::default(),
            ci: None,
            conversation: None,
            stack: crate::model::ReviewStackNav::Pending,
            linked_issues: LinkedIssueKeys::default(),
            offline: RepositoryOfflineMarks::new(),
            offline_generation: 0,
            outbox: OutboxList::default(),
            preview_host: None,
            preview_watch: None,
            preview_generation: 0,
            preview_lookup: None,
            preview_hint: PreviewHint::NotLocal,
        };
        Self::drive_presence(cx);
        Self::drive_members(cx);
        Self::drive_sync(cx);
        let restoring = runtime.restore();
        let initial_messages = messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let jobs = this.upgrade().map(|panel| panel.update(cx, |panel, _| panel.jobs.clone()));
            let restored = match jobs {
                Some(jobs) => {
                    track(
                        &jobs,
                        &initial_messages,
                        copy::JOB_RESTORING_PROVIDER_ACCOUNTS,
                        restoring,
                        cx,
                    )
                    .await
                }
                None => restoring.await,
            };
            match restored {
                Ok(Some(reason)) => {
                    initial_messages.update(cx, |messages, cx| messages.push_keychain(reason, cx));
                }
                Ok(None) => {}
                Err(error) => deliver_from_task(
                    &initial_messages,
                    copy::PR_RESTORE_FAILED,
                    Some(failure_detail(&error)),
                    cx,
                ),
            }
            if let Some(panel) = this.upgrade() {
                panel.update(cx, |panel, cx| {
                    panel.reload(true, cx);
                    panel.load_saved(cx);
                    cx.emit(AccountsRestored);
                });
            }
        })
        .detach();
        let mut changes = runtime.changes();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while changes.changed().await.is_ok() {
                match this.upgrade() {
                    Some(panel) => panel.update(cx, |panel, cx| {
                        panel.reload(false, cx);
                        cx.emit(PullRequestsSynced);
                    }),
                    None => break,
                }
            }
        })
        .detach();
        let refreshes = runtime.refreshes();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let Some(event) = refreshes.lock().await.recv().await else {
                    break;
                };
                match this.upgrade() {
                    Some(panel) => panel.update(cx, |panel, cx| panel.on_fact_refresh(event, cx)),
                    None => break,
                }
            }
        })
        .detach();
        let (health, mut polled) = unbounded_channel();
        runtime.start_polling(health);
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            let key = MessageKey::bare(copy::PR_POLL_GROUP, MessageKind::PullRequestPollFailed);
            while let Some(event) = polled.recv().await {
                messages.update(cx, |messages, cx| match event {
                    PollHealth::Failed(error) => messages.push_keyed(
                        key.clone(),
                        copy::PR_POLL_FAILED,
                        Some(failure_detail(&error)),
                        cx,
                    ),
                    PollHealth::Recovered => messages.dismiss_key(&key, cx),
                });
            }
        })
        .detach();
        panel
    }

    pub fn presence_layer(&self) -> AnyView {
        self.presence_scope.clone().into()
    }

    pub fn provider_accounts_changed(&mut self, cx: &mut Context<Self>) {
        self.clear_previews();
        self.pull_requests = None;
        self.check_queue.clear();
        self.state = PullRequestCardState::Loading;
        self.runtime.wake_poller();
        self.reload(true, cx);
        self.load_saved(cx);
        cx.notify();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        if !self.refresh_clock(cx) {
            return;
        }
        if let Some(pull_requests) = &self.pull_requests {
            self.state = PullRequestCardState::from_pull_requests(
                pull_requests,
                self.filter,
                &self.viewer_teams,
                self.now_seconds,
            )
            .with_sort(self.sort)
            .with_state(self.state_filter)
            .with_chips(filter_chips(&self.inbox_filter))
            .with_deferrals(
                &self.deferrals,
                unix_millis(self.now_seconds),
                self.show_deferred,
            );
        }
    }

    pub fn attach_spaces(&mut self, spaces: Entity<SpacesView>, cx: &mut Context<Self>) {
        cx.observe(&spaces, |_, _, cx| cx.notify()).detach();
        self.spaces = Some(spaces);
    }

    fn set_filter(&mut self, filter: DashboardPullRequestFilter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.leave_multiplan();
        self.local_selected = false;
        self.rebuild(cx);
        cx.notify();
    }

    fn report_error(&self, summary: &'static str, error: &Error, cx: &mut Context<Self>) {
        let detail = failure_detail(error);
        self.messages.update(cx, |messages, cx| messages.push(summary, Some(detail), cx));
    }

    fn on_fact_refresh(&mut self, event: PrFactRefreshEvent, cx: &mut Context<Self>) {
        let account = event.provider_account_id;
        let (kind, code, reset_at, repository, summary) = match event.outcome {
            PrFactRefreshOutcome::Succeeded { skipped, repository } => {
                let group = refresh_group(&account, repository.as_deref());
                self.messages.update(cx, |messages, cx| {
                    messages.dismiss_group(&group, cx);
                    messages.dismiss_group(&account, cx);
                    messages.push_sync_outcome(None, skipped, cx);
                });
                self.reload(false, cx);
                self.poll_multiplan(cx);
                cx.emit(PullRequestsSynced);
                return;
            }
            PrFactRefreshOutcome::SyncFailed { error_code, reset_at, repository } => {
                (MessageKind::SyncFailed, error_code, reset_at, repository, copy::PR_SYNC_FAILED)
            }
            PrFactRefreshOutcome::TargetListingFailed => {
                (MessageKind::TargetListingFailed, None, None, None, copy::PR_TARGET_LISTING_FAILED)
            }
        };
        let detail = sync_failure_detail(
            self.pull_requests.as_ref(),
            &account,
            repository.as_deref(),
            code.as_deref(),
            reset_at,
            crate::model::times::epoch_seconds(std::time::SystemTime::now()),
        );
        let key = MessageKey { group: refresh_group(&account, repository.as_deref()), kind, code };
        self.messages.update(cx, |messages, cx| {
            if let Some(code) = key.code.as_deref() {
                messages.dismiss_group_except(&key.group, &[code], cx);
            }
            messages.push_keyed(key, summary, Some(detail), cx)
        });
    }

    fn reload(&mut self, sweep_when_needed: bool, cx: &mut Context<Self>) {
        let Some(query_state) = self.state_filter.query_state() else {
            let unsupported = Error::Validation { reason: copy::PR_STATE_NOT_QUERYABLE.to_owned() };
            self.report_error(copy::PR_LOAD_FAILED, &unsupported, cx);
            return;
        };
        self.generation += 1;
        self.loading_more = true;
        self.sweep_pending |= sweep_when_needed;
        let generation = self.generation;
        let retained =
            gitvane_core::dashboard_pull_requests::DASHBOARD_PULL_REQUEST_BUCKETS.map(|bucket| {
                self.pull_requests
                    .as_ref()
                    .and_then(|loaded| loaded.groups.iter().find(|group| group.bucket == bucket))
                    .map_or(0, |group| group.rows.len())
            });
        cx.notify();
        let loading = self.runtime.load(self.inbox_filter.clone(), query_state, retained);
        let teams = self.runtime.viewer_teams();
        let deferrals = self.runtime.deferrals();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = match loading.await.and_then(|loaded| Ok((loaded, now_seconds()?))) {
                Ok((loaded, now)) => Ok(cx
                    .background_spawn(async move {
                        let checks = check_items(&loaded, now);
                        (loaded, now, checks)
                    })
                    .await),
                Err(error) => Err(error),
            };
            let teams = teams.await;
            let deferrals = deferrals.await;
            let Some(panel) = this.upgrade() else {
                return;
            };
            let needs_sweep = panel.update(cx, |panel, cx| {
                panel.finish_reload(generation, outcome, (teams, deferrals), cx)
            });
            if needs_sweep {
                panel.update(cx, |panel, cx| panel.sweep(cx));
            }
        })
        .detach();
    }

    fn load_more(
        &mut self,
        bucket: shared_types::pull_request_inbox::PrInboxBucket,
        cx: &mut Context<Self>,
    ) {
        if self.loading_more {
            return;
        }
        let Some(group) = self.pull_requests.as_ref().and_then(|loaded| {
            loaded.groups.iter().find(|group| group.bucket == bucket && group.has_more)
        }) else {
            return;
        };
        let Some(state) = self.state_filter.query_state() else {
            self.report_error(
                copy::PR_LOAD_FAILED,
                &Error::Validation { reason: copy::PR_STATE_NOT_QUERYABLE.to_owned() },
                cx,
            );
            return;
        };
        let offset = group.rows.len();
        let generation = self.generation;
        self.loading_more = true;
        cx.notify();
        let loading = self.runtime.load_page(
            self.inbox_filter.clone(),
            state,
            bucket,
            offset.saturating_sub(1),
        );
        self.spawn_tracked(None, loading, cx, move |panel, outcome, cx| {
            if generation != panel.generation {
                return;
            }
            panel.loading_more = false;
            match outcome {
                Ok(page) => {
                    let Some(loaded) = panel.pull_requests.as_mut() else { return };
                    let Some(group) = loaded
                        .groups
                        .iter_mut()
                        .find(|group| group.bucket == bucket && group.rows.len() == offset)
                    else {
                        return;
                    };
                    let key = |row: &DashboardPullRequestRow| {
                        (
                            row.inbox_row.connection_id.clone(),
                            row.inbox_row.repository_remote_id.clone(),
                            row.number,
                        )
                    };
                    let overlap = usize::from(offset > 0);
                    if offset > 0 && group.rows.last().map(&key) != page.rows.first().map(&key) {
                        panel.reload(false, cx);
                        cx.notify();
                        return;
                    }
                    group.rows.extend(page.rows.into_iter().skip(overlap));
                    group.has_more = page.has_more;
                    group.notice = page.notice;
                    group.account_notices = page.account_notices;
                    panel.check_queue = check_items(loaded, panel.now_seconds);
                    let loaded = loaded.clone();
                    panel.apply(loaded, panel.now_seconds, false, cx);
                }
                Err(error) => panel.report_error(copy::REPO_PR_LOAD_MORE_FAILED, &error, cx),
            }
            cx.notify();
        });
    }

    fn finish_reload(
        &mut self,
        generation: u64,
        outcome: Result<(DashboardPullRequests, i64, Vec<QueueItem>)>,
        (teams, deferrals): (Result<Vec<ConnectionViewerTeams>>, Result<Vec<PullRequestDeferral>>),
        cx: &mut Context<Self>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.loading_more = false;
        self.apply_deferrals(deferrals, cx);
        match teams {
            Ok(stored) => {
                self.viewer_teams =
                    stored.into_iter().map(|record| (record.connection_id, record.teams)).collect();
            }
            Err(error) => {
                self.viewer_teams.clear();
                self.report_error(copy::REPO_PR_TEAMS_UNAVAILABLE, &error, cx);
            }
        }
        let sweep_requested = std::mem::take(&mut self.sweep_pending);
        match outcome {
            Ok((loaded, now, checks)) => {
                self.check_queue = checks;
                let needs_sweep = sweep_requested
                    && (loaded.needs_initial_sweep || has_failure_before(&loaded, self.started_at));
                self.apply(loaded, now, needs_sweep, cx);
                needs_sweep
            }
            Err(error) => {
                let key = load_failure_key();
                self.messages.update(cx, |messages, cx| {
                    messages.push_keyed(key, copy::PR_LOAD_FAILED, Some(failure_detail(&error)), cx)
                });
                self.mark_unavailable(cx);
                false
            }
        }
    }

    fn apply(
        &mut self,
        loaded: DashboardPullRequests,
        now: i64,
        sweep_starts: bool,
        cx: &mut Context<Self>,
    ) {
        let anchor = crate::organisms::PullRequestScrollAnchor::capture(
            &self.visible_groups(),
            &self.scroll,
        );
        let load_key = load_failure_key();
        let hidden_key = MessageKey::bare(
            copy::PR_HIDDEN_COUNT_GROUP,
            MessageKind::PullRequestHiddenCountFailed,
        );
        let hidden_failure = match &loaded.hidden_by_filter {
            HiddenByFilter::Unavailable(error) => Some(failure_detail(error)),
            HiddenByFilter::NotFiltered | HiddenByFilter::Count(_) => None,
        };
        let current: Vec<(MessageKey, PullRequestNotice)> =
            pull_request_notices(&loaded, sweep_starts, self.started_at)
                .into_iter()
                .map(|notice| (notice_key(&notice), notice))
                .collect();
        let announced = std::mem::replace(
            &mut self.announced_notices,
            current.iter().map(|(key, _)| key.clone()).collect(),
        );
        let resolved: Vec<MessageKey> =
            announced.iter().filter(|key| !self.announced_notices.contains(key)).cloned().collect();
        let fresh: Vec<(MessageKey, PullRequestNotice)> =
            current.into_iter().filter(|(key, _)| !announced.contains(key)).collect();
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_key(&load_key, cx);
            for key in &resolved {
                messages.dismiss_key(key, cx);
            }
            for (key, notice) in fresh {
                tracing::warn!(reason = ?notice.reason, "{}", notice.text);
                let detail = notice.detail();
                messages.push_keyed_severity(
                    key,
                    MessageSeverity::Warning,
                    notice.text,
                    detail,
                    cx,
                );
            }
            match hidden_failure {
                Some(reason) => {
                    messages.push_keyed(hidden_key, copy::PR_HIDDEN_COUNT_FAILED, Some(reason), cx)
                }
                None => messages.dismiss_key(&hidden_key, cx),
            }
        });
        self.pull_requests = Some(loaded);
        self.now_seconds = now;
        self.rebuild(cx);
        if let Some(anchor) = anchor {
            anchor.restore(&self.visible_groups(), &self.scroll);
        }
        self.load_selected_previews(cx);
        self.refresh_merge_options(false, cx);
        self.refresh_offline_marks(cx);
        cx.notify();
    }

    pub(crate) fn refresh_offline_marks(&mut self, cx: &mut Context<Self>) {
        let PullRequestCardState::Ready(view) = &self.state else {
            return;
        };
        let mut repositories: Vec<(String, String)> = view
            .groups
            .iter()
            .flat_map(|group| &group.rows)
            .map(|row| (row.connection_id.clone(), row.repository_remote_id.clone()))
            .collect();
        repositories.sort();
        repositories.dedup();
        self.offline_generation += 1;
        let generation = self.offline_generation;
        let work = self.runtime.offline_marks(repositories);
        self.spawn_tracked(None, work, cx, move |panel, outcome, cx| {
            if generation != panel.offline_generation {
                return;
            }
            match outcome {
                Ok(marks) => {
                    panel.offline = marks;
                    panel.load_outbox(cx);
                    cx.notify();
                }
                Err(error) => panel.report_error(copy::OFFLINE_LOAD_FAILED, &error, cx),
            }
        });
    }

    fn load_outbox(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().filter(|row| row_has_outbox(&self.offline, row)) else {
            self.outbox.clear();
            return;
        };
        let generation = self.outbox.begin(OutboxKey::of(&row));
        let work = self.runtime.outbox_entries(
            row.connection_id.clone(),
            row.repository_remote_id.clone(),
            row.number,
        );
        self.spawn_tracked(None, work, cx, move |panel, outcome, cx| {
            if !panel.outbox.admits(generation) {
                return;
            }
            match outcome {
                Ok(entries) => panel.outbox.set(&entries),
                Err(error) => panel.report_error(copy::OUTBOX_LOAD_FAILED, &error, cx),
            }
        });
    }

    fn outbox_intent(&mut self, intent: OutboxIntent, cx: &mut Context<Self>) {
        if let Some(operation) = self.outbox.apply(intent, cx) {
            self.resolve_outbox(operation, cx);
        }
        cx.notify();
    }

    fn resolve_outbox(&mut self, operation: PullRequestSnapshotOperation, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let key = OutboxKey::of(&row);
        if !self.outbox.holds(&key) {
            return;
        }
        let work = self.runtime.resolve_outbox(
            row.connection_id.clone(),
            row.repository_remote_id.clone(),
            operation,
        );
        self.spawn_tracked(copy::JOB_RESOLVING_OUTBOX, work, cx, |panel, outcome, cx| {
            if let Err(error) = outcome {
                panel.report_error(copy::OUTBOX_RESOLVE_FAILED, &error, cx);
            }
            panel.refresh_offline_marks(cx);
            cx.emit(OfflineStateChanged);
        });
    }

    fn mark_unavailable(&mut self, cx: &mut Context<Self>) {
        if self.pull_requests.is_none() {
            self.state = PullRequestCardState::Unavailable;
        }
        cx.notify();
    }

    pub fn sweep(&mut self, cx: &mut Context<Self>) {
        if self.syncing {
            self.sweep_queued = true;
            return;
        }
        self.syncing = true;
        cx.notify();
        let sweeping = self.runtime.sweep();
        self.spawn_tracked(copy::JOB_SYNCING_PULL_REQUESTS, sweeping, cx, |panel, outcome, cx| {
            panel.messages.update(cx, |messages, cx| match &outcome {
                Ok(_) => messages.dismiss_group(PR_SWEEP_GROUP, cx),
                Err(error) => {
                    let key = MessageKey::bare(PR_SWEEP_GROUP, MessageKind::SyncFailed);
                    messages.push_keyed(key, copy::PR_SYNC_FAILED, Some(failure_detail(error)), cx)
                }
            });
            panel.syncing = false;
            panel.reload(false, cx);
            if std::mem::take(&mut panel.sweep_queued) {
                panel.sweep(cx);
            }
        });
    }

    pub fn account_lines(&self) -> Vec<(ProviderKind, String)> {
        let mut lines: Vec<(ProviderKind, String)> = self
            .pull_requests
            .iter()
            .flat_map(|loaded| loaded.account_identities.values())
            .map(|identity| (identity.kind, identity.login.clone()))
            .collect();
        lines.sort();
        lines
    }

    pub fn programme_choices(&self) -> SourceState<Vec<MultiplanChoice>> {
        match self.multiplan.summary_load {
            MultiplanLoad::Idle => SourceState::Idle,
            MultiplanLoad::Loading => SourceState::Loading,
            MultiplanLoad::Failed => SourceState::Failed,
            MultiplanLoad::Loaded => SourceState::Ready(self.multiplan.choices()),
        }
    }

    pub fn request_accounts_settings(&mut self, cx: &mut Context<Self>) {
        cx.emit(AccountsSettingsRequested);
    }

    pub fn has_review_targets(&self) -> bool {
        self.pull_requests.as_ref().is_some_and(has_review_targets)
    }

    pub fn review_targets(&self) -> Vec<ReviewTarget> {
        self.pull_requests
            .as_ref()
            .map_or_else(Vec::new, |loaded| review_targets(loaded, self.now_seconds))
    }

    pub fn check_items(&self) -> Vec<QueueItem> {
        self.check_queue.clone()
    }

    pub fn summary_state(&self) -> Option<PullRequestSummaryState> {
        match &self.state {
            PullRequestCardState::Loading => Some(PullRequestSummaryState::Loading),
            PullRequestCardState::Ready(card) => Some(PullRequestSummaryState::Ready(card.counts)),
            PullRequestCardState::Hidden => Some(PullRequestSummaryState::NotConnected),
            PullRequestCardState::Unavailable => None,
        }
    }

    pub fn row_refs(&self) -> impl Iterator<Item = &PullRequestRowView> {
        let card = match &self.state {
            PullRequestCardState::Ready(card) => Some(card),
            _ => None,
        };
        card.into_iter().flat_map(|card| card.groups.iter()).flat_map(|group| group.rows.iter())
    }

    pub fn apply_submitted_review(
        &mut self,
        target: &ReviewTarget,
        verdict: ReviewVerdict,
        cx: &mut Context<Self>,
    ) {
        if let PullRequestCardState::Ready(card) = &mut self.state {
            card.groups
                .iter_mut()
                .flat_map(|group| group.rows.iter_mut())
                .filter(|row| {
                    row.connection_id == target.connection_id
                        && row.repository_remote_id == target.remote_id
                        && row.number == target.number
                })
                .for_each(|row| row.apply_review_verdict(verdict));
        }
        self.sweep(cx);
        cx.notify();
    }

    pub fn rows(&self) -> Vec<PullRequestRowView> {
        self.row_refs().cloned().collect()
    }

    pub fn notification_runtime(&self) -> Arc<PullRequestRuntime> {
        Arc::clone(&self.runtime)
    }

    pub fn shown_review(&self) -> Option<(String, u64)> {
        if self.multiplan.selected || self.local_selected {
            return None;
        }
        self.selected_row().map(|row| (row.repository_remote_id, row.number))
    }

    pub fn shown_programme(&self) -> Option<String> {
        self.multiplan.current().filter(|_| self.multiplan.selected).map(str::to_owned)
    }

    pub fn shows_programmes(&self) -> bool {
        self.multiplan.selected
    }

    pub fn open_notified_review(&mut self, identity: ProviderPrIdentity, cx: &mut Context<Self>) {
        let resolving = self.runtime.multiplan_review_target(identity);
        self.review_open_generation += 1;
        let generation = self.review_open_generation;
        self.spawn_tracked(
            copy::JOB_OPENING_NOTIFIED_REVIEW,
            resolving,
            cx,
            move |panel, outcome, cx| {
                if panel.review_open_generation != generation {
                    return;
                }
                match outcome {
                    Ok(target) => panel.request_review(target, cx),
                    Err(error) => panel.report_error(copy::NOTIFICATION_OPEN_FAILED, &error, cx),
                }
            },
        );
    }

    pub fn open_row(&mut self, row: &PullRequestRowView, cx: &mut Context<Self>) {
        self.request_review(ReviewTarget::from_row(row), cx);
    }

    fn open_checks(&mut self, key: &str, cx: &mut Context<Self>) {
        self.select_row(key, cx);
        let target = self.row_refs().find(|row| row.key == key).map(ReviewTarget::from_row);
        if let Some(target) = target {
            cx.emit(ChecksRequested(target.in_list(self.row_refs())));
        }
    }

    fn request_review(&mut self, target: ReviewTarget, cx: &mut Context<Self>) {
        cx.emit(ReviewRequested(target.in_list(self.row_refs())));
    }

    fn select_row(&mut self, key: &str, cx: &mut Context<Self>) {
        self.selection_settle = None;
        self.show_selected(key, cx);
        self.load_selected_details(cx);
    }

    fn clear_previews(&mut self) {
        self.preview_generation += 1;
        self.preview_watch = None;
        self.preview_host = None;
        self.preview_lookup = None;
        self.preview_hint = PreviewHint::NotLocal;
    }

    fn show_selected(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.selected.as_deref() != Some(key) {
            self.clear_previews();
        }
        self.selected = Some(key.to_owned());
        self.bar.reset();
        self.ci = None;
        self.conversation = None;
        self.stack = crate::model::ReviewStackNav::Pending;
        self.load_outbox(cx);
        cx.notify();
    }

    fn load_selected_details(&mut self, cx: &mut Context<Self>) {
        self.load_selected_previews(cx);
        if let Some(row) = self.selected_row() {
            let key = row.key.clone();
            self.stack = crate::model::ReviewStackNav::Pending;
            crate::views::conversation::spawn_review_stack(
                self.runtime.repositories().cloned(),
                &row,
                self.jobs.clone(),
                self.messages.clone(),
                move |panel: &mut Self| {
                    (panel.selected.as_ref() == Some(&key)).then_some(&mut panel.stack)
                },
                cx,
            );
        }
        self.refresh_merge_options(false, cx);
        self.load_ci(cx);
    }

    fn preview_failed(&mut self, error: &Error, cx: &mut Context<Self>) {
        self.preview_hint = PreviewHint::Failed;
        self.report_error(copy::PREVIEW_FAILED, error, cx);
    }

    fn load_selected_previews(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            self.clear_previews();
            return;
        };
        let item = self
            .pull_requests
            .as_ref()
            .and_then(|loaded| {
                loaded.groups.iter().flat_map(|group| &group.rows).find(|item| {
                    item.number == row.number
                        && item.inbox_row.connection_id == row.connection_id
                        && item.inbox_row.repository_remote_id == row.repository_remote_id
                })
            })
            .map(|item| item.inbox_row.pull_request.clone());
        let lookup = (row.key.clone(), item.as_ref().map(|item| item.head_oid.clone()));
        if self.preview_lookup.as_ref() == Some(&lookup) {
            if let (Some(host), Some(item)) = (&self.preview_host, &item) {
                match crate::model::preview_inputs(std::slice::from_ref(item)) {
                    Ok(inputs) => host.update(cx, |host, cx| {
                        host.sync_inputs(Some(inputs), Some(row.number));
                        host.settle_previews(cx);
                    }),
                    Err(error) => self.preview_failed(&error, cx),
                }
            }
            return;
        }
        self.clear_previews();
        self.preview_lookup = Some(lookup);
        let prepared: Result<_> = (|| {
            let item = item.ok_or_else(|| Error::Validation {
                reason: copy::REVIEW_PREVIEW_TARGET_MISSING.to_owned(),
            })?;
            let model = crate::model::preview_inputs(std::slice::from_ref(&item))?;
            Ok((self.runtime.repositories()?.clone(), model))
        })();
        let (runtime, model) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                self.preview_failed(&error, cx);
                return;
            }
        };
        self.preview_generation += 1;
        let generation = self.preview_generation;
        self.preview_hint = PreviewHint::Looking;
        let loading =
            runtime.review_repository_path(ReviewTarget::from_row(&row).workspace_review());
        self.spawn_tracked(None, loading, cx, move |panel, outcome, cx| {
            if panel.preview_generation != generation || panel.selected.as_ref() != Some(&row.key) {
                return;
            }
            panel.preview_hint = PreviewHint::NotLocal;
            cx.notify();
            match outcome {
                Ok(Some(linked)) => {
                    let host = cx.new(|cx| {
                        super::pull_request_preview::PullRequestPreviewHost::new(
                            runtime,
                            linked.path,
                            model,
                            Some(row.number),
                            panel.messages.clone(),
                            panel.jobs.clone(),
                            cx,
                        )
                    });
                    panel.preview_watch = Some(cx.observe(&host, |_, _, cx| cx.notify()));
                    panel.preview_host = Some(host);
                    cx.notify();
                }
                Ok(None) => {}
                Err(error) => panel.preview_failed(&error, cx),
            }
        });
    }

    fn refresh_merge_options(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else { return };
        let Some(revision) = self.bar.begin_merge_options(&row, force) else { return };
        let work = self.runtime.repositories().map(|runtime| runtime.merge_options(&row));
        spawn_merge_options(
            revision,
            work,
            self.messages.clone(),
            |panel: &mut Self| &mut panel.bar,
            cx,
        );
    }

    fn report_ci_failure(&self, error: &Error, cx: &mut Context<Self>) {
        let key = MessageKey::bare(copy::PR_CI_GROUP, MessageKind::PullRequestNotice);
        self.messages.update(cx, |messages, cx| {
            messages.push_keyed(key, copy::REPO_PR_CI_FAILED, Some(failure_detail(error)), cx)
        });
    }

    fn load_conversation(&self, row: &PullRequestRowView, cx: &mut Context<Self>) {
        let reads = ReviewTarget::from_row(row).repository().and_then(|repository| {
            Ok(self.runtime.repositories()?.review_conversation(repository, row.number))
        });
        let key = row.key.clone();
        spawn_conversation(
            reads,
            self.jobs.clone(),
            self.messages.clone(),
            move |panel: &mut Self| {
                (panel.selected.as_deref() == Some(key.as_str())).then_some(&mut panel.conversation)
            },
            cx,
        );
    }

    fn load_linked_issues(&mut self, row: &PullRequestRowView, cx: &mut Context<Self>) {
        self.linked_issues = LinkedIssueKeys::of(row, &[]);
        let loading = match self.runtime.repositories() {
            Ok(runtime) => runtime.pull_request_issues(ReviewTarget::from_row(row)),
            Err(error) => return self.report_linked_issues_failure(&error, cx),
        };
        let key = row.key.clone();
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_ISSUES,
            loading,
            cx,
            move |panel, outcome, cx| match outcome {
                Ok(stored) => panel.linked_issues.add_stored(&key, stored),
                Err(error) => panel.report_linked_issues_failure(&error, cx),
            },
        );
    }

    fn report_linked_issues_failure(&self, error: &Error, cx: &mut Context<Self>) {
        let key = MessageKey::bare(copy::PR_ISSUES_GROUP, MessageKind::PullRequestNotice);
        self.messages.update(cx, |messages, cx| {
            messages.push_keyed(
                key,
                copy::REVIEW_ISSUES_LOAD_FAILED,
                Some(failure_detail(error)),
                cx,
            )
        });
    }

    fn issue_open(entity: Entity<Self>, target: ReviewTarget) -> IssueOpen {
        Rc::new(move |key: &str, _: IssueClick, _: Point<Pixels>, cx: &mut App| {
            let requested = IssueRequested { target: target.clone(), key: key.to_owned() };
            entity.update(cx, |_, cx| cx.emit(requested));
        })
    }

    fn load_ci(&mut self, cx: &mut Context<Self>) {
        self.ci = None;
        self.conversation = None;
        let Some(row) = self.selected_row() else {
            return;
        };
        self.load_conversation(&row, cx);
        self.load_linked_issues(&row, cx);
        let key = row.key.clone();
        let loading = ReviewTarget::from_row(&row).repository().and_then(|repository| {
            Ok(self.runtime.repositories()?.repository_ci_insights(repository, row.number))
        });
        let loading = match loading {
            Ok(loading) => loading,
            Err(error) => {
                self.report_ci_failure(&error, cx);
                return;
            }
        };
        self.ci = Some(CiInsightsBody::Loading);
        spawn_ci_insights(
            self.jobs.clone(),
            self.messages.clone(),
            loading,
            cx,
            move |panel, outcome, cx| {
                if panel.selected.as_deref() != Some(key.as_str()) {
                    return;
                }
                match outcome {
                    Ok(body) => panel.ci = Some(body),
                    Err(error) => {
                        panel.ci = None;
                        panel.report_ci_failure(&error, cx);
                    }
                }
            },
        );
    }

    fn selected_row(&self) -> Option<PullRequestRowView> {
        let key = self.selected.as_deref()?;
        self.rows().into_iter().find(|row| row.key == key)
    }

    pub fn merge_shortcut(&mut self, kind: MergeShortcutKind, cx: &mut Context<Self>) {
        if !self.multiplan.selected && !self.local_selected {
            self.bar_action(kind.bar_action(), cx)
        }
    }

    fn bar_action(&mut self, action: PullRequestBarAction, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        if action == PullRequestBarAction::TakeOffline {
            let set = Ok(OfflineSet::ReviewTargets(vec![ReviewTarget::from_row(&row)]));
            self.bar.apply(PullRequestBarAction::SetOverflow(false), &row, false);
            self.take_offline(set, cx);
            cx.notify();
            return;
        }
        if action == PullRequestBarAction::Defer {
            self.bar.apply(PullRequestBarAction::SetOverflow(false), &row, false);
            self.open_defer_prompt(cx);
            cx.notify();
            return;
        }
        match self.bar.apply(action, &row, false) {
            PullRequestBarEffect::None => {}
            PullRequestBarEffect::OpenReview(target) => self.request_review(target, cx),
            PullRequestBarEffect::OpenInBrowser(_) => self.open_in_browser(row.web_url.clone(), cx),
            PullRequestBarEffect::StartStack(_) => self.messages.update(cx, |messages, cx| {
                messages.push_warning(copy::PR_START_STACK_REPOSITORY_CLOSED, cx)
            }),
            PullRequestBarEffect::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
            PullRequestBarEffect::Run(command) => self.run_command(command, cx),
            PullRequestBarEffect::SearchReviewers(query) => {
                let pool = ReviewerPool::of(self.row_refs(), &row);
                let revision = self.bar.begin_reviewer_search(pool);
                let runtime = self.runtime.repositories().cloned();
                spawn_reviewer_search(
                    revision,
                    move || runtime.map(|runtime| runtime.reviewer_candidates(&row, query)),
                    self.messages.clone(),
                    |panel: &mut Self| &mut panel.bar,
                    Self::bar_action,
                    cx,
                );
            }
            PullRequestBarEffect::CountDrafts(revision, command) => {
                match self.runtime.repositories() {
                    Ok(runtime) => spawn_sent_drafts(
                        revision,
                        *command,
                        runtime,
                        self.messages.clone(),
                        |panel: &mut Self| &mut panel.bar,
                        cx,
                    ),
                    Err(error) => self.messages.update(cx, |messages, cx| {
                        messages.push_error(copy::REVIEW_DRAFTS_COUNT_FAILED, &error, cx)
                    }),
                }
            }
            PullRequestBarEffect::Refused(reason) => {
                self.messages.update(cx, |messages, cx| messages.push_warning(reason, cx))
            }
            PullRequestBarEffect::Failed(error) => self.messages.update(cx, |messages, cx| {
                messages.push_error(copy::PR_ACTION_FAILED_TO_START, &error, cx)
            }),
        }
        cx.notify();
    }

    fn run_command(&mut self, command: PullRequestCommand, cx: &mut Context<Self>) {
        let work = self
            .runtime
            .repositories()
            .and_then(|runtime| pull_request_command_work(runtime, None, command.clone()));
        let posted_comment = command.posted_comment();
        match work {
            Ok(work) => spawn_pull_request_command(
                &command,
                work,
                (self.jobs.clone(), self.messages.clone()),
                |panel: &mut Self| &mut panel.bar,
                |_: &mut Self, _: &Error, _: &mut Context<Self>| false,
                move |panel: &mut Self, delivered, cx| {
                    let posted = panel.bar.finish(delivered, posted_comment.as_ref());
                    panel.refresh_merge_options(true, cx);
                    if delivered {
                        panel.sweep(cx);
                    }
                    if let (true, Some(row)) = (posted, panel.selected_row()) {
                        panel.load_conversation(&row, cx);
                    }
                },
                cx,
            ),
            Err(error) => {
                self.bar.finish(false, command.posted_comment().as_ref());
                self.messages.update(cx, |messages, cx| {
                    messages.push_error(command.failure_summary(), &error, cx)
                });
            }
        }
    }

    pub fn unsent_text(&self) -> Vec<&'static str> {
        let text = self.text_editor.holds_text().then_some(copy::REVIEW_UNSENT_PULL_REQUEST_TEXT);
        self.bar.unsent_text().into_iter().chain(text).collect()
    }

    pub fn discard_unsent_text(&mut self) {
        self.bar.discard_unsent_text();
        self.text_editor.discard();
    }

    pub fn open_in_browser(&self, url: Option<String>, cx: &mut Context<Self>) {
        open_external(Ok(url), copy::REVIEW_OPEN_FAILED, &self.messages, None, cx);
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        if let Some(search) = &self.search {
            search.focus(window, cx);
        }
    }

    fn search_focused(&self, window: &Window, cx: &App) -> bool {
        self.search
            .as_ref()
            .is_some_and(|search| search.state().focus_handle(cx).is_focused(window))
    }

    fn search_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let focused = [
            (SearchTarget::Nearby, &self.nearby_search, self.multiplan.nearby_query_is_empty()),
            (SearchTarget::List, &self.search, self.query.is_empty()),
        ]
        .into_iter()
        .find_map(|(target, slot, query_empty)| {
            let search = slot.as_ref()?;
            search
                .state()
                .focus_handle(cx)
                .is_focused(window)
                .then(|| (target, search, search_key(key, query_empty)))
        });
        let Some((target, search, outcome)) = focused else {
            return false;
        };
        match outcome {
            SearchKey::Release => window.focus(&self.focus, cx),
            SearchKey::Clear => {
                search.set_value("", window, cx);
                match target {
                    SearchTarget::Nearby => self.multiplan.set_nearby_query(String::new()),
                    SearchTarget::List => self.query.clear(),
                }
            }
            SearchKey::Ignore => {}
        }
        cx.notify();
        true
    }

    fn visible_groups(&self) -> Vec<BrowserGroup<'_>> {
        let PullRequestCardState::Ready(view) = &self.state else {
            return Vec::new();
        };
        browser_groups(view, &self.query, &self.collapsed_stacks)
    }

    fn move_selection(&mut self, movement: CardMove, cx: &mut Context<Self>) {
        let groups = self.visible_groups();
        let keys: Vec<&str> =
            groups.iter().flat_map(|group| group.rows.iter().map(|row| row.key.as_str())).collect();
        let position = |key: &str| keys.iter().position(|listed| *listed == key);
        let current = self.selected.as_deref().and_then(|key| {
            position(key).or_else(|| {
                position(groups.iter().find_map(|group| stack_lead_of(&group.stacks, key))?)
            })
        });
        let Some(key) = cursor_target(movement, current, keys.len())
            .and_then(|index| keys.get(index))
            .map(|key| (*key).to_owned())
        else {
            return;
        };
        self.show_selected(&key, cx);
        load_when_settled(
            self,
            |panel| &mut panel.selection_settle,
            Self::load_selected_details,
            cx,
        );
        reveal_row(&self.visible_groups(), &key, &self.scroll);
    }

    fn list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.defer_prompt.is_some() || self.defer_key(event, cx) {
            return;
        }
        let Some(key) = self.list_keys.resolve(&event.keystroke) else {
            return;
        };
        match key {
            PullRequestKey::Move(movement) => self.move_selection(movement, cx),
            PullRequestKey::Open => {
                if let Some(row) = self.selected_row() {
                    self.open_row(&row, cx);
                }
            }
            PullRequestKey::FocusSearch => self.focus_search(window, cx),
            PullRequestKey::Escape => {
                match escape_step(!self.query.is_empty(), self.selected.is_some()) {
                    EscapeStep::ClearQuery => {
                        self.query.clear();
                        if let Some(search) = &self.search {
                            search.set_value("", window, cx);
                        }
                    }
                    EscapeStep::ClearSelection => {
                        self.selected = None;
                        self.clear_previews();
                        self.ci = None;
                        self.conversation = None;
                    }
                    EscapeStep::Leave => return,
                }
                cx.notify();
            }
        }
    }

    fn shown_width(&self, side: SplitSide, window: &Window) -> f32 {
        let available = crate::views::stage_width(window);
        let nav = self.nav.fit(SplitSide::Sidebar, theme::PANE_DETAIL_MIN_PX, available);
        match side {
            SplitSide::Sidebar => nav,
            _ => self.detail.fit(SplitSide::PullRequest, nav, available),
        }
    }

    fn save_panes(&mut self, cx: &mut Context<Self>) {
        self.pane_persistence
            .save(SavedPaneWidths { nav: self.nav.width(), detail: self.detail.width() }, cx);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.save_panes(cx);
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
        self.pane_persistence.cancel_restore();
        let width = self.shown_width(side, window);
        self.drag = Some(SplitDrag::begin(side, side.pointer(event.position), width));
        cx.notify();
    }

    fn reset_split(&mut self, side: SplitSide, cx: &mut Context<Self>) {
        self.pane_persistence.cancel_restore();
        *self.layout(side) = SplitLayout::new(side);
        self.save_panes(cx);
        cx.notify();
    }

    fn layout(&mut self, side: SplitSide) -> &mut SplitLayout {
        match side {
            SplitSide::Sidebar => &mut self.nav,
            _ => &mut self.detail,
        }
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else {
            return;
        };
        if event.pressed_button == Some(MouseButton::Left) {
            let side = drag.side();
            self.layout(side).set_width(drag.size_at(side.pointer(event.position)));
            cx.notify();
        } else {
            self.end_drag(cx);
        }
    }
}

impl EventEmitter<AccountsRestored> for PullRequestPanel {}
impl EventEmitter<PullRequestsSynced> for PullRequestPanel {}
impl EventEmitter<OfflineStateChanged> for PullRequestPanel {}

pub struct ReviewRequested(pub ReviewTarget);
pub struct ChecksRequested(pub ReviewTarget);

impl EventEmitter<ChecksRequested> for PullRequestPanel {}

impl EventEmitter<ReviewRequested> for PullRequestPanel {}

pub struct IssueRequested {
    pub target: ReviewTarget,
    pub key: String,
}

impl EventEmitter<IssueRequested> for PullRequestPanel {}

pub struct MultiplanReviewRequested(pub ReviewTarget);

impl EventEmitter<MultiplanReviewRequested> for PullRequestPanel {}

pub struct RepositoryActionRequested(pub RepositoryAction);

impl EventEmitter<RepositoryActionRequested> for PullRequestPanel {}

pub struct PlanStackRequested;

impl EventEmitter<PlanStackRequested> for PullRequestPanel {}

pub struct AccountsSettingsRequested;

impl EventEmitter<AccountsSettingsRequested> for PullRequestPanel {}

impl PullRequestPanel {
    fn on_panel(action: fn(&mut Self, &mut Context<Self>), cx: &Context<Self>) -> ClickHandler {
        Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| action(this, cx)))
    }

    fn on_keyed(
        action: fn(&mut Self, &str, &mut Context<Self>),
        id: &str,
        cx: &Context<Self>,
    ) -> ClickHandler {
        let owned = id.to_owned();
        Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| action(this, &owned, cx)))
    }

    fn rows_scope(&mut self, _window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let PullRequestCardState::Ready(view) = &self.state else {
            return Some(Empty.into_any_element());
        };
        let on_action: SavedHandler = forward(cx.entity(), Self::saved_action);
        let on_row = |row: &PullRequestRowView| Self::on_keyed(Self::select_row, &row.key, cx);
        let rows = PullRequestRows {
            loading: self.loading_more,
            offline: &self.offline,
            now_seconds: self.now_seconds,
            query: &self.query,
            collapsed_stacks: &self.collapsed_stacks,
            selected: self.selected.as_deref(),
            scroll: &self.scroll,
        };
        let list = pull_request_list(view, &rows, &on_action, &on_row);
        Some(v_flex().size_full().child(list).into_any_element())
    }

    fn detail_scope(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let on_panel = |action: fn(&mut Self, &mut Context<Self>)| Self::on_panel(action, cx);
        let on_tab = |apply: fn(&mut MultiplanTab)| tap_multiplan(cx.entity(), apply);
        let on_pick = |id: &str| Self::on_keyed(Self::pick_multiplan_pr, id, cx);
        let on_note = |question: &str| -> TextEditHandler {
            let question = question.to_owned();
            edit_multiplan(cx.entity(), move |tab, text| tab.set_note(&question, text))
        };
        let on_ask_edit = |field: AskField| -> TextEditHandler {
            edit_multiplan(cx.entity(), move |tab, text| tab.set_ask_field(field, text))
        };
        let on_ask = |action: AskAction| on_value(cx.entity(), action, Self::multiplan_ask_action);
        let on_question =
            |action: QuestionAction| on_value(cx.entity(), action, Self::multiplan_question_action);
        let on_multiplan: ActionHandler<MultiplanAction> =
            forward(cx.entity(), Self::multiplan_action);
        let multiplan_detail_body = self.multiplan.selected.then(|| {
            multiplan_detail(
                &self.multiplan,
                MultiplanDetailHandlers {
                    on_pick: &on_pick,
                    on_close: on_panel(Self::close_multiplan_pr),
                    on_repository: on_panel(Self::open_multiplan_repository),
                    on_action: &on_multiplan,
                    panel: PanelHandlers {
                        on_action: &on_question,
                        on_ask: &on_ask,
                        on_ask_edit: &on_ask_edit,
                        on_note: &on_note,
                        on_confirm: on_panel(Self::toggle_multiplan_confirm),
                        on_toggle_agent_questions: on_panel(Self::toggle_multiplan_agent_questions),
                        on_approve: on_panel(Self::approve_multiplan_pr),
                        on_start: on_panel(Self::start_multiplan_pr_build),
                        on_open_pr: on_panel(Self::open_multiplan_pull_request),
                        draft_pr: self.multiplan.draft_pr(),
                        on_toggle_draft_pr: on_tab(MultiplanTab::toggle_draft_pr),
                        on_copy_hash: on_tab(MultiplanTab::mark_hash_copied),
                    },
                },
                |path, branch| RepositoryView::branch_color(path, branch, cx),
            )
        });
        let on_bar: RepositoryPullRequestsHandler =
            forward(cx.entity(), |this, action, cx| match action {
                RepositoryPullRequestsAction::Bar(bar) => this.bar_action(*bar, cx),
                RepositoryPullRequestsAction::Show(number) => {
                    let sibling = this.selected_row().and_then(|row| {
                        let index = this.stack.position_of(number)?;
                        this.stack.sibling(index, &ReviewTarget::from_row(&row))
                    });
                    if let Some(target) = sibling {
                        this.request_review(target, cx);
                    }
                }
                RepositoryPullRequestsAction::Preview(..)
                | RepositoryPullRequestsAction::Comparison(_) => {
                    if let Some(host) = &this.preview_host {
                        let handler =
                            super::pull_request_preview::PullRequestPreviewHost::handler(host);
                        handler(action, cx);
                    }
                }
                _ => {}
            });
        let (preview, comparison) = self.preview_host.as_ref().map_or((None, None), |host| {
            host.read(cx).panels(self.selected_row().map(|row| row.number))
        });
        let on_outbox: ActionHandler<OutboxIntent> = forward(cx.entity(), Self::outbox_intent);
        let selected = self.selected_row();
        let on_issue =
            selected.as_ref().map(|row| Self::issue_open(cx.entity(), ReviewTarget::from_row(row)));
        let on_edit_text = selected.as_ref().and_then(|row| {
            let target = TextTarget {
                repository: ReviewTarget::from_row(row).repository().ok()?,
                number: row.number,
            };
            let access = |view: &Self| Ok(view.runtime.pull_request_text_access());
            Some(edit_text_click(access, target, cx))
        });
        let loading = matches!(self.state, PullRequestCardState::Loading);
        let body = match (multiplan_detail_body, &selected) {
            (Some(body), _) => body,
            (None, Some(row)) => pull_request_detail(
                &PullRequestDetail {
                    placement: DetailPlacement::Pane,
                    stack: &self.stack,
                    row,
                    ci: self.ci.as_ref(),
                    preview_unavailable: Some(self.preview_hint.text()),
                    preview: preview.as_ref(),
                    comparison: comparison.as_ref(),
                    conversation: self.conversation.as_deref(),
                    issues: self.linked_issues.keys_of(row),
                    on_issue: on_issue.as_ref(),
                    links: None,
                    on_edit_text: on_edit_text.as_ref(),
                    bar: self.bar.view_for(row, false),
                    confirmation: self.bar.confirmation(row),
                    outbox: Some(OutboxConflicts {
                        views: self.outbox.views(),
                        on_action: &on_outbox,
                    }),
                },
                &on_bar,
            ),
            (None, None) if loading => pull_request_detail_loading(),
            (None, None) => pull_request_detail_empty(),
        };
        Some(
            pull_request_detail_pane(self.shown_width(SplitSide::PullRequest, window), body)
                .into_any_element(),
        )
    }
}

impl Render for PullRequestPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.saved_dialog.follow_inside(self.saved.dialog_open(), window, cx);
        let text_editor = pull_request_text_view(self, window, cx);
        let pr_search = search_state(
            &mut self.search,
            copy::REPO_PR_SEARCH_PLACEHOLDER,
            window,
            cx,
            |view, query| view.query = query,
        );
        let nearby_search = search_state(
            &mut self.nearby_search,
            copy::MULTIPLAN_NEARBY_SEARCH_PLACEHOLDER,
            window,
            cx,
            |view, query| view.multiplan.set_nearby_query(query),
        );
        let revision = if self.multiplan.selected { self.revision_row(window, cx) } else { None };
        let saved_menu = self.saved_menu_panel(window, cx);
        let defer_modal = self.defer_modal(cx);
        if let Some(host) = &self.preview_host {
            host.update(cx, |host, cx| host.take_focus(window, &self.focus, cx));
        }
        let (preview_modal, preview_form) =
            self.preview_host.as_ref().map_or((None, None), |host| {
                let handler = super::pull_request_preview::PullRequestPreviewHost::handler(host);
                let host = host.read(cx);
                (host.preview_modal(&handler), host.preview_form(&handler))
            });
        let on_action: SavedHandler = forward(cx.entity(), Self::saved_action);
        let on_menu: SavedMenuHandler = forward(cx.entity(), Self::open_saved_menu);
        let on_panel = |action: fn(&mut Self, &mut Context<Self>)| Self::on_panel(action, cx);
        let on_keyed = |action: fn(&mut Self, &str, &mut Context<Self>), id: &str| {
            Self::on_keyed(action, id, cx)
        };
        let graph_area = self.graph_bounds.get();
        self.multiplan.settle_graph((graph_area.width, graph_area.height));
        let on_canvas: CanvasHandler = forward(cx.entity(), Self::multiplan_canvas_action);
        let on_multiplan: ActionHandler<MultiplanAction> =
            forward(cx.entity(), Self::multiplan_action);
        if self.multiplan.animating() {
            window.request_animation_frame();
        }
        let multiplan = self.multiplan.selected.then(|| {
            multiplan_view(
                &self.multiplan,
                MultiplanHandlers {
                    on_action: &on_multiplan,
                    nearby_search: &nearby_search,
                    canvas_bounds: &self.graph_bounds,
                    canvas_focus: &self.graph_focus,
                    on_canvas: &on_canvas,
                    revision,
                    link_offer: self
                        .spaces
                        .as_ref()
                        .map(|spaces| SpacesView::link_offer(spaces, cx)),
                },
            )
            .into_any_element()
        });
        let on_local_row = |path: &Path, id: &str| -> ClickHandler {
            let (path, id) = (path.to_path_buf(), id.to_owned());
            Box::new(cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.emit(LocalPullRequestRequested { path: path.clone(), id: id.clone() })
            }))
        };
        let local_body = self.local_selected.then(|| {
            local_pull_requests_list(&self.local_groups, &on_local_row).into_any_element()
        });
        let handlers = PullRequestCentreHandlers {
            on_action: &on_action,
            on_sync: on_panel(Self::sweep),
            on_plan_stack: Box::new(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.header_menu = None;
                cx.emit(PlanStackRequested)
            })),
            menu: self.header_menu,
            sort: self.sort,
            filters_panel: filter_popover(
                &self.saved,
                self.inbox_filter.query.is_some(),
                &on_action,
            ),
            rows: self
                .rows_scope
                .clone()
                .cached(StyleRefinement::default().flex_1().min_h_0().w_full())
                .into_any_element(),
            search: &pr_search,
            programme_scroll: &self.programme_scroll,
            multiplan_body: multiplan.or(local_body),
        };
        let hidden = matches!(self.state, PullRequestCardState::Hidden);
        let centre = match &self.state {
            PullRequestCardState::Loading => Some(pull_request_loading_card()),
            PullRequestCardState::Hidden if !self.local_selected && !self.multiplan.selected => {
                Some(pull_request_no_account(Box::new(
                    cx.listener(|panel, _: &ClickEvent, _, cx| panel.request_accounts_settings(cx)),
                )))
            }
            _ => pull_request_centre(&self.state, self.syncing, handlers),
        };
        let forms = saved_forms(&self.saved, &self.saved_dialog.trap, &on_action);
        let nav = centre.is_some().then(|| {
            let on_programme = |id: &str| on_keyed(Self::open_programme, id);
            pull_request_nav(
                PullRequestNavView {
                    width_px: self.shown_width(SplitSide::Sidebar, window),
                    multiplan_selected: self.multiplan.selected,
                    local_selected: self.local_selected,
                    local_count: local_pull_request_count(&self.local_groups),
                    local_only: hidden,
                    programmes: self.multiplan.choices(),
                    saved: &self.saved,
                },
                PullRequestNavHandlers {
                    on_multiplan: on_panel(Self::open_multiplan),
                    on_local: on_panel(Self::open_local_bucket),
                    on_compose: on_panel(Self::compose_multiplan),
                    on_programme: &on_programme,
                    on_action: &on_action,
                    on_menu: &on_menu,
                },
            )
        });
        let nav = nav.map(|nav| {
            nav.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.saved.reclaim_list();
                    window.focus(&this.focus, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
        });
        let split_handle = |id: &'static str, side: SplitSide| {
            split_pane_handle(
                id,
                self.drag.is_some_and(|drag| drag.side() == side),
                side.axis(),
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.begin_drag(side, event, window, cx)
                }),
                cx.listener(move |this, _: &ClickEvent, _, cx| this.reset_split(side, cx)),
            )
        };
        let handle = split_handle(PR_DETAIL_SPLIT_HANDLE_ID, SplitSide::PullRequest);
        let nav_handle = split_handle(PR_NAV_SPLIT_HANDLE_ID, SplitSide::Sidebar);
        let nav_gutter = nav.is_some().then(|| split_gutter(Some(nav_handle)));
        let list = v_flex().flex_1().min_w_0().min_h_0().gap_3().children(centre);
        div()
            .flex()
            .size_full()
            .track_focus(&self.focus)
            .when(self.search_focused(window, cx), |view| view.key_context(TAB_OWNER_CONTEXT))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    if this.saved.dialog_open()
                        || this
                            .preview_host
                            .as_ref()
                            .is_some_and(|host| host.read(cx).is_modal_open())
                    {
                        return;
                    }
                    this.saved.release_list();
                    let on_canvas = this.graph_focus.is_focused(window)
                        && this.focus.contains_focused(window, cx);
                    if !on_canvas {
                        window.focus(&this.focus, cx);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag_to(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_drag(cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.saved.dialog_open()
                    || this.preview_host.as_ref().is_some_and(|host| host.read(cx).is_modal_open())
                {
                    this.list_keys.reset();
                    return;
                }
                if this.search_key(event, window, cx)
                    || typing_in_field(window, cx)
                    || this.multiplan_graph_key(event, window, cx)
                {
                    this.list_keys.reset();
                    return;
                }
                if this.saved.claims_key(&event.keystroke.key) {
                    this.list_keys.reset();
                    this.saved_key(event, cx)
                } else {
                    this.list_key(event, window, cx)
                }
            }))
            .children(nav)
            .children(nav_gutter)
            .child(list)
            .child(split_gutter(Some(handle)))
            .child(self.detail_scope.clone().cached(RepositoryView::pane_style(
                self.shown_width(SplitSide::PullRequest, window),
            )))
            .children(forms)
            .children(saved_menu)
            .children(defer_modal)
            .children(preview_modal)
            .children(preview_form)
            .children(text_editor)
    }
}
