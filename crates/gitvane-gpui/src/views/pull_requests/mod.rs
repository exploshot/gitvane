use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequestFilter, DashboardPullRequests, HiddenByFilter, dashboard_default_filter,
};
use gitvane_core::pr_fact_refresh::{PrFactRefreshEvent, PrFactRefreshOutcome};
use gpui::prelude::*;
use gpui::{
    App, AsyncApp, ClickEvent, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Render, ScrollHandle, WeakEntity, Window, div,
};
use shared_errors::Result;
use shared_types::provider::ProviderKind;
use shared_types::pull_request_inbox::PrInboxFilter;
use tokio::sync::mpsc::unbounded_channel;

use crate::atoms::{
    ActionHandler, ClickHandler, MouseDownHandler, SearchInput, SearchKey, TextEditHandler,
    search_key, split_gutter, split_pane_handle, typing_in_field,
};
use crate::copy;
use crate::element_ids::{PR_DETAIL_SPLIT_HANDLE_ID, PR_NAV_SPLIT_HANDLE_ID};
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{
    MessageCentre, MessageKey, MessageKind, MessageSeverity, PR_SWEEP_GROUP, deliver_from_task,
};
use crate::model::{
    AskAction, AskField, CanvasBounds, CardMove, EscapeStep, FilterChipTarget, MultiplanChoice,
    MultiplanLoad, MultiplanPopover, MultiplanSection, MultiplanTab, PullRequestBarAction,
    PullRequestBarEffect, PullRequestBarState, PullRequestCardState, PullRequestCommand,
    PullRequestKey, PullRequestNotice, PullRequestRowView, PullRequestSummaryState, QuestionAction,
    QueueItem, Rect, RepositoryAction, RepositoryPullRequestsAction, ReviewTarget, SavedAction,
    SavedPullRequests, SourceState, SplitDrag, SplitLayout, SplitSide, WindowField, check_items,
    cursor_target, escape_step, filter_chips, is_browsable, pull_request_notices,
    sync_failure_detail,
};
use crate::organisms::{
    BrowserGroup, CanvasHandler, MultiplanDetailHandlers, MultiplanHandlers, OverviewHandlers,
    PanelHandlers, PullRequestCentreHandlers, PullRequestDetail, PullRequestNavHandlers,
    PullRequestNavView, RepositoryPullRequestsHandler, SavedHandler, filter_popover,
    multiplan_detail, multiplan_view, pull_request_centre, pull_request_detail,
    pull_request_detail_empty, pull_request_detail_loading, pull_request_detail_pane,
    pull_request_loading_card, pull_request_nav, pull_request_no_account, reveal_row, saved_forms,
};
use crate::pull_requests::{PollHealth, PullRequestRuntime, now_seconds};
use crate::shortcuts::TAB_OWNER_CONTEXT;
use crate::views::{pull_request_command_work, spawn_pull_request_command};

mod multiplan;
mod saved;

pub struct AccountsRestored;

fn edit_multiplan(
    entity: Entity<PullRequestPanel>,
    apply: impl Fn(&mut MultiplanTab, String) + 'static,
) -> TextEditHandler {
    Box::new(move |text, _, cx| {
        entity.update(cx, |this, cx| {
            apply(&mut this.multiplan, text);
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

fn hidden_count_key() -> MessageKey {
    MessageKey {
        group: copy::PR_HIDDEN_COUNT_GROUP.to_owned(),
        kind: MessageKind::PullRequestPollFailed,
        code: None,
    }
}

fn notice_key(notice: &PullRequestNotice) -> MessageKey {
    MessageKey {
        group: copy::PR_NOTICE_GROUP.to_owned(),
        kind: MessageKind::PullRequestNotice,
        code: Some(notice.identity()),
    }
}

fn sweep_failure_key() -> MessageKey {
    MessageKey { group: PR_SWEEP_GROUP.to_owned(), kind: MessageKind::SyncFailed, code: None }
}

fn load_failure_key() -> MessageKey {
    MessageKey {
        group: copy::PR_LOAD_GROUP.to_owned(),
        kind: MessageKind::PullRequestLoadFailed,
        code: None,
    }
}

pub struct PullRequestPanel {
    runtime: Arc<PullRequestRuntime>,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    inbox_filter: PrInboxFilter,
    saved: SavedPullRequests,
    focus: FocusHandle,
    pull_requests: Option<DashboardPullRequests>,
    now_seconds: i64,
    filter: DashboardPullRequestFilter,
    state: PullRequestCardState,
    syncing: bool,
    generation: u64,
    sweep_pending: bool,
    announced_notices: Vec<MessageKey>,
    multiplan: MultiplanTab,
    graph_bounds: CanvasBounds,
    graph_focus: FocusHandle,
    multiplan_generation: u64,
    query: String,
    search: Option<SearchInput>,
    multiplan_search: Option<SearchInput>,
    selected: Option<String>,
    scroll: ScrollHandle,
    detail: SplitLayout,
    nav: SplitLayout,
    drag: Option<SplitDrag>,
    bar: PullRequestBarState,
}

impl PullRequestPanel {
    pub fn new(
        runtime: Arc<PullRequestRuntime>,
        messages: Entity<MessageCentre>,
        cx: &mut Context<Self>,
    ) -> Self {
        let panel = Self {
            runtime: Arc::clone(&runtime),
            messages: messages.clone(),
            jobs: cx.new(|_| BackgroundJobs::new()),
            inbox_filter: dashboard_default_filter(),
            saved: SavedPullRequests::default(),
            focus: cx.focus_handle(),
            pull_requests: None,
            now_seconds: 0,
            filter: DashboardPullRequestFilter::default(),
            state: PullRequestCardState::Loading,
            syncing: false,
            generation: 0,
            sweep_pending: false,
            announced_notices: Vec::new(),
            multiplan: MultiplanTab::default(),
            graph_bounds: Rc::new(Cell::new(Rect::default())),
            graph_focus: cx.focus_handle(),
            multiplan_generation: 0,
            query: String::new(),
            search: None,
            multiplan_search: None,
            selected: None,
            scroll: ScrollHandle::new(),
            detail: SplitLayout::new(SplitSide::PullRequest),
            nav: SplitLayout::new(SplitSide::Sidebar),
            drag: None,
            bar: PullRequestBarState::default(),
        };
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
            if let Err(error) = restored {
                deliver_from_task(
                    &initial_messages,
                    copy::PR_RESTORE_FAILED,
                    Some(error.to_string()),
                    cx,
                );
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
                    Some(panel) => panel.update(cx, |panel, cx| panel.reload(false, cx)),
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
            let key = MessageKey {
                group: copy::PR_POLL_GROUP.to_owned(),
                kind: MessageKind::PullRequestPollFailed,
                code: None,
            };
            while let Some(event) = polled.recv().await {
                messages.update(cx, |messages, cx| match event {
                    PollHealth::Failed(error) => messages.push_keyed(
                        key.clone(),
                        copy::PR_POLL_FAILED,
                        Some(error.to_string()),
                        cx,
                    ),
                    PollHealth::Recovered => messages.dismiss_key(&key, cx),
                });
            }
        })
        .detach();
        panel
    }

    pub fn provider_accounts_changed(&mut self, cx: &mut Context<Self>) {
        self.pull_requests = None;
        self.state = PullRequestCardState::Loading;
        self.runtime.wake_poller();
        self.reload(true, cx);
        self.load_saved(cx);
        cx.notify();
    }

    fn rebuild(&mut self) {
        if let Some(pull_requests) = &self.pull_requests {
            self.state = PullRequestCardState::from_pull_requests(
                pull_requests,
                self.filter,
                self.now_seconds,
            )
            .with_chips(filter_chips(&self.inbox_filter));
        }
    }

    fn set_filter(&mut self, filter: DashboardPullRequestFilter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.multiplan.selected = false;
        self.rebuild();
        cx.notify();
    }

    fn on_fact_refresh(&mut self, event: PrFactRefreshEvent, cx: &mut Context<Self>) {
        let account = event.provider_account_id;
        let (kind, code, reason, summary) = match event.outcome {
            PrFactRefreshOutcome::Succeeded { skipped } => {
                self.messages.update(cx, |messages, cx| {
                    messages.dismiss_group(&account, cx);
                    messages.push_skipped_pull_requests(skipped, cx);
                });
                self.reload(false, cx);
                return;
            }
            PrFactRefreshOutcome::SyncFailed { error_code, reason } => {
                (MessageKind::SyncFailed, error_code, reason, copy::PR_SYNC_FAILED)
            }
            PrFactRefreshOutcome::TargetListingFailed => {
                (MessageKind::TargetListingFailed, None, None, copy::PR_TARGET_LISTING_FAILED)
            }
        };
        let detail = sync_failure_detail(
            self.pull_requests.as_ref(),
            &account,
            code.as_deref(),
            reason.as_deref(),
        );
        let key = MessageKey { group: account, kind, code };
        self.messages.update(cx, |messages, cx| {
            if let Some(code) = key.code.as_deref() {
                messages.dismiss_group_except(&key.group, code, cx);
            }
            messages.push_keyed(key, summary, Some(detail), cx)
        });
    }

    fn reload(&mut self, sweep_when_needed: bool, cx: &mut Context<Self>) {
        self.generation += 1;
        self.sweep_pending |= sweep_when_needed;
        let generation = self.generation;
        let loading = self.runtime.load(self.inbox_filter.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await.and_then(|loaded| Ok((loaded, now_seconds()?)));
            let Some(panel) = this.upgrade() else {
                return;
            };
            let needs_sweep =
                panel.update(cx, |panel, cx| panel.finish_reload(generation, outcome, cx));
            if needs_sweep {
                panel.update(cx, |panel, cx| panel.sweep(cx));
            }
        })
        .detach();
    }

    fn finish_reload(
        &mut self,
        generation: u64,
        outcome: Result<(DashboardPullRequests, i64)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        let sweep_requested = std::mem::take(&mut self.sweep_pending);
        match outcome {
            Ok((loaded, now)) => {
                let needs_sweep = sweep_requested && loaded.needs_initial_sweep;
                self.apply(loaded, now, cx);
                needs_sweep
            }
            Err(error) => {
                let key = load_failure_key();
                self.messages.update(cx, |messages, cx| {
                    messages.push_keyed(key, copy::PR_LOAD_FAILED, Some(error.to_string()), cx)
                });
                self.mark_unavailable(cx);
                false
            }
        }
    }

    fn apply(&mut self, loaded: DashboardPullRequests, now: i64, cx: &mut Context<Self>) {
        let load_key = load_failure_key();
        let hidden_key = hidden_count_key();
        let hidden_failure = match &loaded.hidden_by_filter {
            HiddenByFilter::Unavailable(error) => Some(error.to_string()),
            HiddenByFilter::NotFiltered | HiddenByFilter::Count(_) => None,
        };
        let current: Vec<(MessageKey, PullRequestNotice)> = pull_request_notices(&loaded)
            .into_iter()
            .map(|notice| (notice_key(&notice), notice))
            .collect();
        let resolved: Vec<MessageKey> = self
            .announced_notices
            .iter()
            .filter(|announced| !current.iter().any(|(key, _)| key == *announced))
            .cloned()
            .collect();
        let fresh: Vec<(MessageKey, PullRequestNotice)> = current
            .iter()
            .filter(|(key, _)| !self.announced_notices.contains(key))
            .cloned()
            .collect();
        self.announced_notices = current.into_iter().map(|(key, _)| key).collect();
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_key(&load_key, cx);
            for key in &resolved {
                messages.dismiss_key(key, cx);
            }
            for (key, notice) in fresh {
                messages.push_keyed_severity(
                    key,
                    MessageSeverity::Warning,
                    notice.text,
                    notice.login,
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
        self.rebuild();
        cx.notify();
    }

    fn mark_unavailable(&mut self, cx: &mut Context<Self>) {
        if self.pull_requests.is_none() {
            self.state = PullRequestCardState::Unavailable;
        }
        cx.notify();
    }

    fn sweep(&mut self, cx: &mut Context<Self>) {
        if self.syncing {
            return;
        }
        self.syncing = true;
        cx.notify();
        let sweeping = self.runtime.sweep();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_SYNCING_PULL_REQUESTS, sweeping, cx).await;
            messages.update(cx, |messages, cx| match &outcome {
                Ok(_) => messages.dismiss_group(PR_SWEEP_GROUP, cx),
                Err(error) => {
                    let key = sweep_failure_key();
                    messages.dismiss_key(&key, cx);
                    messages.push_keyed(key, copy::PR_SYNC_FAILED, Some(error.to_string()), cx)
                }
            });
            if let Some(panel) = this.upgrade() {
                panel.update(cx, |panel, cx| {
                    panel.syncing = false;
                    panel.reload(false, cx);
                });
            }
        })
        .detach();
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

    pub fn check_items(&self) -> Vec<QueueItem> {
        match &self.pull_requests {
            Some(loaded) => check_items(loaded, self.now_seconds),
            None => Vec::new(),
        }
    }

    pub fn summary_state(&self) -> Option<PullRequestSummaryState> {
        match &self.state {
            PullRequestCardState::Loading => Some(PullRequestSummaryState::Loading),
            PullRequestCardState::Ready(card) => Some(PullRequestSummaryState::Ready(card.counts)),
            PullRequestCardState::Hidden | PullRequestCardState::Unavailable => None,
        }
    }

    pub fn rows(&self) -> Vec<PullRequestRowView> {
        match &self.state {
            PullRequestCardState::Ready(card) => {
                card.groups.iter().flat_map(|group| group.rows.iter().cloned()).collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn open_row(&mut self, row: &PullRequestRowView, cx: &mut Context<Self>) {
        cx.emit(ReviewRequested(ReviewTarget::from_row(row)));
    }

    fn select_row(&mut self, key: &str, cx: &mut Context<Self>) {
        self.selected = Some(key.to_owned());
        self.bar.reset();
        cx.notify();
    }

    fn selected_row(&self) -> Option<PullRequestRowView> {
        let key = self.selected.as_deref()?;
        self.rows().into_iter().find(|row| row.key == key)
    }

    fn bar_action(&mut self, action: PullRequestBarAction, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        match self.bar.apply(action, &row, false) {
            PullRequestBarEffect::None => {}
            PullRequestBarEffect::OpenReview(target) => cx.emit(ReviewRequested(target)),
            PullRequestBarEffect::OpenInBrowser(_) => self.open_selected_in_browser(cx),
            PullRequestBarEffect::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
            PullRequestBarEffect::Run(command) => self.run_command(command, cx),
            PullRequestBarEffect::Refused(reason) => self.messages.update(cx, |messages, cx| {
                messages.push_severity(MessageSeverity::Warning, reason, None, None, cx)
            }),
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
        match work {
            Ok(work) => spawn_pull_request_command(
                &command,
                work,
                self.jobs.clone(),
                self.messages.clone(),
                |panel: &mut Self, succeeded, cx| {
                    panel.bar.finish();
                    if succeeded {
                        panel.sweep(cx);
                    }
                },
                cx,
            ),
            Err(error) => {
                self.bar.finish();
                self.messages.update(cx, |messages, cx| {
                    messages.push_error(command.failure_summary(), &error, cx)
                });
            }
        }
    }

    fn open_selected_in_browser(&mut self, cx: &mut Context<Self>) {
        let url = self.selected_row().and_then(|row| row.web_url).filter(|url| is_browsable(url));
        match url {
            Some(url) => cx.open_url(&url),
            None => self.messages.update(cx, |messages, cx| {
                messages.push_severity(
                    MessageSeverity::Warning,
                    copy::REVIEW_OPEN_FAILED,
                    None,
                    None,
                    cx,
                )
            }),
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
        if let Some(search) = self
            .multiplan_search
            .as_ref()
            .filter(|search| search.state().focus_handle(cx).is_focused(window))
        {
            match search_key(event.keystroke.key.as_str(), self.multiplan.query_is_empty()) {
                SearchKey::Release => window.focus(&self.focus, cx),
                SearchKey::Clear => {
                    search.set_value("", window, cx);
                    self.multiplan.set_query(String::new());
                }
                SearchKey::Ignore => {}
            }
            cx.notify();
            return true;
        }
        let Some(search) = self.search.as_ref().filter(|_| self.search_focused(window, cx)) else {
            return false;
        };
        match search_key(event.keystroke.key.as_str(), self.query.is_empty()) {
            SearchKey::Release => window.focus(&self.focus, cx),
            SearchKey::Clear => {
                search.set_value("", window, cx);
                self.query.clear();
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
        view.groups
            .iter()
            .map(|group| BrowserGroup {
                caption: Some(group.heading),
                rows: group.rows.iter().filter(|row| row.matches(&self.query)).collect(),
            })
            .filter(|group| !group.rows.is_empty())
            .collect()
    }

    fn move_selection(&mut self, movement: CardMove, cx: &mut Context<Self>) {
        let keys: Vec<String> = self
            .visible_groups()
            .iter()
            .flat_map(|group| group.rows.iter().map(|row| row.key.clone()))
            .collect();
        let current =
            self.selected.as_deref().and_then(|key| keys.iter().position(|k| k.as_str() == key));
        let Some(key) =
            cursor_target(movement, current, keys.len()).and_then(|index| keys.get(index))
        else {
            return;
        };
        self.select_row(key, cx);
        reveal_row(&self.visible_groups(), key, &self.scroll);
    }

    fn list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = PullRequestKey::of(&event.keystroke) else {
            return;
        };
        match key {
            PullRequestKey::Move(movement) => self.move_selection(movement, cx),
            PullRequestKey::Open => {
                if let Some(row) = self.selected_row() {
                    self.open_row(&row, cx);
                }
            }
            PullRequestKey::FocusSearch => {
                if let Some(search) = &self.search {
                    search.focus(window, cx);
                }
            }
            PullRequestKey::Escape => {
                match escape_step(!self.query.is_empty(), self.selected.is_some()) {
                    EscapeStep::ClearQuery => {
                        self.query.clear();
                        if let Some(search) = &self.search {
                            search.set_value("", window, cx);
                        }
                    }
                    EscapeStep::ClearSelection => self.selected = None,
                    EscapeStep::Leave => return,
                }
                cx.notify();
            }
        }
    }

    fn begin_drag(&mut self, side: SplitSide, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let width = self.layout(side).width();
        self.drag = Some(SplitDrag::begin(side, side.pointer(event.position), width));
        cx.notify();
    }

    fn reset_split(&mut self, side: SplitSide, cx: &mut Context<Self>) {
        *self.layout(side) = SplitLayout::new(side);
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
        } else {
            self.drag = None;
        }
        cx.notify();
    }
}

impl EventEmitter<AccountsRestored> for PullRequestPanel {}

pub struct ReviewRequested(pub ReviewTarget);

impl EventEmitter<ReviewRequested> for PullRequestPanel {}

pub struct RepositoryActionRequested(pub RepositoryAction);

impl EventEmitter<RepositoryActionRequested> for PullRequestPanel {}

pub struct AccountsSettingsRequested;

impl EventEmitter<AccountsSettingsRequested> for PullRequestPanel {}

impl Render for PullRequestPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let search_state = self
            .search
            .get_or_insert_with(|| {
                SearchInput::new(copy::PR_SEARCH_PLACEHOLDER, window, cx, |view, query, _, cx| {
                    view.query = query;
                    cx.notify()
                })
            })
            .state()
            .clone();
        let multiplan_search = self
            .multiplan_search
            .get_or_insert_with(|| {
                SearchInput::new(
                    copy::MULTIPLAN_SEARCH_PLACEHOLDER,
                    window,
                    cx,
                    |view, query, _, cx| {
                        view.multiplan.set_query(query);
                        cx.notify()
                    },
                )
            })
            .state()
            .clone();
        let on_filter =
            |filter: DashboardPullRequestFilter| on_value(cx.entity(), filter, Self::set_filter);
        let on_chip = |target: FilterChipTarget| {
            on_value(cx.entity(), SavedAction::RemoveChip(target), Self::saved_action)
        };
        let on_action: SavedHandler = forward(cx.entity(), Self::saved_action);
        let on_panel = |action: fn(&mut Self, &mut Context<Self>)| -> ClickHandler {
            Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| action(this, cx)))
        };
        let on_keyed =
            |action: fn(&mut Self, &str, &mut Context<Self>), id: &str| -> ClickHandler {
                let owned = id.to_owned();
                Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| action(this, &owned, cx)))
            };
        let on_row = |row: &PullRequestRowView| on_keyed(Self::select_row, &row.key);
        let on_tab = |apply: fn(&mut MultiplanTab)| tap_multiplan(cx.entity(), apply);
        let on_section = |section: MultiplanSection| {
            tap_multiplan(cx.entity(), move |tab| tab.section = section)
        };
        let on_pick = |id: &str| on_keyed(Self::pick_multiplan_pr, id);
        let on_add = |id: &str| on_keyed(Self::add_multiplan_pr, id);
        let on_edit = |apply: fn(&mut MultiplanTab, String)| -> TextEditHandler {
            edit_multiplan(cx.entity(), apply)
        };
        let on_window_edit = |field: WindowField| -> TextEditHandler {
            edit_multiplan(cx.entity(), move |tab, text| tab.set_window_field(field, text))
        };
        let on_ask_edit = |field: AskField| -> TextEditHandler {
            edit_multiplan(cx.entity(), move |tab, text| tab.set_ask_field(field, text))
        };
        let on_ask = |action: AskAction| on_value(cx.entity(), action, Self::multiplan_ask_action);
        let on_window_day =
            |day: i32| tap_multiplan(cx.entity(), move |tab| tab.toggle_window_day(day));
        let on_repository_filter = |name: &str| {
            let owned = name.to_owned();
            tap_multiplan(cx.entity(), move |tab| tab.toggle_repository_filter(&owned))
        };
        let on_goal_toggle = || on_tab(MultiplanTab::toggle_goal_editor);
        let on_popover = |kind: MultiplanPopover| {
            tap_multiplan(cx.entity(), move |tab| tab.toggle_popover(kind))
        };
        let on_popover_dismiss = || -> MouseDownHandler {
            Box::new(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.multiplan.close_popover();
                cx.notify()
            }))
        };
        let on_stack_repository =
            |path: &str| on_keyed(Self::choose_multiplan_stack_repository, path);
        let on_stack_pick = |id: &str| on_keyed(Self::create_multiplan_from_stack, id);
        let on_question =
            |action: QuestionAction| on_value(cx.entity(), action, Self::multiplan_question_action);
        let graph_area = self.graph_bounds.get();
        self.multiplan.settle_graph((graph_area.width, graph_area.height));
        let on_canvas: CanvasHandler = forward(cx.entity(), Self::multiplan_canvas_action);
        let multiplan = self.multiplan.selected.then(|| {
            multiplan_view(
                &self.multiplan,
                MultiplanHandlers {
                    on_section: &on_section,
                    on_pick: &on_pick,
                    on_retry: on_panel(Self::open_multiplan),
                    on_title: on_edit(MultiplanTab::set_title),
                    on_title_enter: forward(cx.entity(), |this, _, cx| this.create_multiplan(cx)),
                    on_create: on_panel(Self::create_multiplan),
                    on_stack_open: on_panel(Self::open_multiplan_stack_pick),
                    on_stack_cancel: on_tab(MultiplanTab::close_stack_pick),
                    on_stack_repository: &on_stack_repository,
                    on_stack_pick: &on_stack_pick,
                    overview: OverviewHandlers {
                        search: &multiplan_search,
                        on_refresh: on_panel(Self::refresh_multiplan_builds),
                        on_add: &on_add,
                        on_goal_toggle: &on_goal_toggle,
                        on_goal_edit: on_edit(MultiplanTab::set_goal),
                        on_goal_apply: on_panel(Self::change_multiplan_goal),
                        on_popover: &on_popover,
                        on_popover_dismiss: &on_popover_dismiss,
                        on_window_edit: &on_window_edit,
                        on_window_day: &on_window_day,
                        on_window_enabled: on_tab(MultiplanTab::toggle_window_enabled),
                        on_window_apply: on_panel(Self::change_multiplan_window),
                        on_repository_filter: &on_repository_filter,
                        canvas_bounds: &self.graph_bounds,
                        canvas_focus: &self.graph_focus,
                        on_canvas: &on_canvas,
                    },
                },
            )
            .into_any_element()
        });
        let multiplan_detail_body = self.multiplan.selected.then(|| {
            multiplan_detail(
                &self.multiplan,
                MultiplanDetailHandlers {
                    on_pick: &on_pick,
                    on_close: on_panel(Self::close_multiplan_pr),
                    on_mark_read: on_panel(Self::mark_multiplan_read),
                    on_repository: on_panel(Self::open_multiplan_repository),
                    panel: PanelHandlers {
                        on_action: &on_question,
                        on_ask: &on_ask,
                        on_ask_edit: &on_ask_edit,
                        on_note: on_edit(MultiplanTab::set_note),
                        on_confirm: on_panel(Self::toggle_multiplan_confirm),
                        on_approve: on_panel(Self::approve_multiplan_pr),
                        on_start: on_panel(Self::start_multiplan_pr_build),
                        on_copy_hash: on_tab(MultiplanTab::mark_hash_copied),
                    },
                },
            )
        });
        let handlers = PullRequestCentreHandlers {
            on_filter: &on_filter,
            on_sync: on_panel(Self::sweep),
            on_filters: on_value(cx.entity(), SavedAction::ToggleFilters, Self::saved_action),
            on_dismiss_filters: Box::new(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.saved_action(SavedAction::CloseFilters, cx)
            })),
            on_chip: &on_chip,
            filters_panel: filter_popover(
                &self.saved,
                self.inbox_filter.query.is_some(),
                &on_action,
            ),
            on_row: &on_row,
            query: &self.query,
            search: &search_state,
            selected: self.selected.as_deref(),
            scroll: &self.scroll,
            multiplan_body: multiplan,
        };
        let loading = matches!(self.state, PullRequestCardState::Loading);
        let hidden = matches!(self.state, PullRequestCardState::Hidden);
        let centre = match &self.state {
            PullRequestCardState::Loading => Some(pull_request_loading_card()),
            PullRequestCardState::Hidden => Some(pull_request_no_account(Box::new(
                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(AccountsSettingsRequested)),
            ))),
            _ => pull_request_centre(&self.state, self.syncing, handlers),
        };
        let forms = (centre.is_some() && !loading && !hidden)
            .then(|| saved_forms(&self.saved, &on_action))
            .flatten();
        let nav = (centre.is_some() && !hidden).then(|| {
            let on_programme = |id: &str| on_keyed(Self::open_programme, id);
            pull_request_nav(
                PullRequestNavView {
                    width_px: self.nav.width(),
                    counts: match &self.state {
                        PullRequestCardState::Ready(card) => Some(card.counts),
                        _ => None,
                    },
                    filter: self.filter,
                    multiplan_selected: self.multiplan.selected,
                    programmes: self.multiplan.choices(),
                    saved: &self.saved,
                },
                PullRequestNavHandlers {
                    on_filter: &on_filter,
                    on_multiplan: on_panel(Self::open_multiplan),
                    on_compose: on_panel(Self::compose_multiplan),
                    on_programme: &on_programme,
                    on_action: &on_action,
                },
            )
        });
        let on_bar: RepositoryPullRequestsHandler = forward(cx.entity(), |this, action, cx| {
            if let RepositoryPullRequestsAction::Bar(bar) = action {
                this.bar_action(bar, cx)
            }
        });
        let selected = self.selected_row();
        let detail_body = match (multiplan_detail_body, &selected) {
            (Some(body), _) => body,
            (None, Some(row)) => pull_request_detail(
                &PullRequestDetail {
                    row,
                    ci: None,
                    preview: None,
                    bar: self.bar.view(false),
                    confirmation: self.bar.confirmation(row),
                },
                &on_bar,
            ),
            (None, None) if loading => pull_request_detail_loading(),
            (None, None) => pull_request_detail_empty(),
        };
        let handle = split_pane_handle(
            PR_DETAIL_SPLIT_HANDLE_ID,
            self.drag.is_some(),
            SplitSide::PullRequest.axis(),
            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.begin_drag(SplitSide::PullRequest, event, cx)
            }),
            cx.listener(|this, _: &ClickEvent, _, cx| this.reset_split(SplitSide::PullRequest, cx)),
        );
        let nav_handle = split_pane_handle(
            PR_NAV_SPLIT_HANDLE_ID,
            self.drag.is_some(),
            SplitSide::Sidebar.axis(),
            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.begin_drag(SplitSide::Sidebar, event, cx)
            }),
            cx.listener(|this, _: &ClickEvent, _, cx| this.reset_split(SplitSide::Sidebar, cx)),
        );
        let nav_gutter = nav.is_some().then(|| split_gutter(Some(nav_handle)));
        let list = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_3()
            .children(centre)
            .children(forms);
        div()
            .flex()
            .size_full()
            .track_focus(&self.focus)
            .when(self.search_focused(window, cx), |view| view.key_context(TAB_OWNER_CONTEXT))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| window.focus(&this.focus, cx)),
            )
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag_to(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.drag = None;
                    cx.notify()
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.search_key(event, window, cx) {
                    return;
                }
                if typing_in_field(window, cx) {
                    return;
                }
                if this.multiplan_graph_key(event, cx) {
                    return;
                }
                if this.saved.focused().is_some() {
                    this.saved_key(event, cx)
                } else {
                    this.list_key(event, window, cx)
                }
            }))
            .children(nav)
            .children(nav_gutter)
            .child(list)
            .child(split_gutter(Some(handle)))
            .child(pull_request_detail_pane(self.detail.width(), detail_body))
    }
}
