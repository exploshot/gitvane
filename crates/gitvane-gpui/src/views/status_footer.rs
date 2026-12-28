use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, Bounds, ClickEvent, Context, Div, Entity, FocusHandle, KeyDownEvent,
    MouseDownEvent, Pixels, Render, Role, SharedString, Stateful, Task, WeakEntity, Window, div,
    px,
};
use gpui_component::input::InputState;
use shared_errors::{Error, Result};
use shared_types::profile_writer::ProfileWriterState;
use store::engine::MetricsSnapshot;
use workspace_runtime::profile_writer::derive_profile_writer_state;

use crate::atoms::{
    BadgeTone, ClickHandler, IconName, IconSize, SearchInput, TooltipExt, badge, icon_sized, named,
    press, pressable,
};
use crate::copy;
use crate::element_ids::{
    FOOTER_UPDATE_ID, JOBS_PANEL_SELECTOR, KEY_ESCAPE, TERMINAL_FOOTER_TOGGLE_ID,
    terminal_footer_tab_count_id,
};
use crate::jobs::{BackgroundJobs, JobCanceller, JobOpener};
use crate::messages::{MessageCentre, MessageKey, MessageKind, MessageSeverity};
use crate::model::{FooterBranch, group_messages, unread_rows};
use crate::molecules::{
    FocusTrap, MessagesTrigger, engine_metrics_badge, messages_trigger, profile_writer_badge,
};
use crate::organisms::{
    FooterWidgets, JobsTrigger, StatusBarState, jobs_panel, jobs_trigger, message_list,
    repository_label, status_bar,
};
use crate::runtime::run_on;
use crate::shortcuts::{OPEN_SHORTCUTS_ID, ShortcutRegistry, ToggleTerminalPanel};
use crate::theme;
use crate::views::{AppUpdates, DashboardView};
use gpui_base::v_flex;

const PROFILE_WRITER_STATE_GROUP: &str = "profile-writer-state";
const PROFILE_WRITER_REFRESH_GROUP: &str = "profile-writer-refresh";
const ENGINE_METRICS_REFRESH_GROUP: &str = "engine-metrics-refresh";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalFooterSummary {
    pub tab_count: usize,
    pub disabled_reason: Option<&'static str>,
}

struct Popover {
    open: bool,
    trigger_focus: FocusHandle,
    panel_focus: FocusHandle,
    trigger_bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl Popover {
    fn new(cx: &mut App) -> Self {
        Self {
            open: false,
            trigger_focus: cx.focus_handle(),
            panel_focus: cx.focus_handle(),
            trigger_bounds: Rc::new(Cell::new(Bounds::default())),
        }
    }

    fn open(&mut self, window: &mut Window, cx: &mut App) {
        self.open = true;
        window.focus(&self.panel_focus, cx);
    }

    fn close_restoring_focus(&mut self, window: &mut Window, cx: &mut App) {
        self.open = false;
        window.focus(&self.trigger_focus, cx);
    }

    fn close_on_outside(&mut self, event: &MouseDownEvent) {
        if !self.trigger_bounds.get().contains(&event.position) {
            self.open = false;
        }
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut App) {
        if self.open {
            self.close_restoring_focus(window, cx);
        } else {
            self.open(window, cx);
        }
    }
}

pub struct StatusFooter {
    messages: Entity<MessageCentre>,
    dashboard: Entity<DashboardView>,
    jobs: Entity<BackgroundJobs>,
    profile_writer: Option<ProfileWriterState>,
    engine_metrics: Option<MetricsSnapshot>,
    updates: Option<Entity<AppUpdates>>,
    show_engine_metrics: bool,
    messages_popover: Popover,
    jobs_popover: Popover,
    jobs_tick: Option<Task<()>>,
    review_label: Option<SharedString>,
    repository: Option<SharedString>,
    branch: Option<FooterBranch>,
    shortcuts_open: bool,
    shortcuts_query: String,
    shortcuts_filter: Option<SearchInput>,
    seen_below: u64,
    shortcuts_focus: FocusHandle,
    shortcuts_return_focus: Option<FocusHandle>,
    terminal: Option<TerminalFooterSummary>,
}

impl StatusFooter {
    pub fn new(
        messages: Entity<MessageCentre>,
        dashboard: Entity<DashboardView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let jobs = dashboard.read(cx).jobs().clone();
        cx.observe(&messages, |_, _, cx| cx.notify()).detach();
        cx.observe(&dashboard, |_, _, cx| cx.notify()).detach();
        cx.observe(&jobs, |_, _, cx| cx.notify()).detach();
        Self {
            messages,
            dashboard,
            jobs,
            profile_writer: None,
            engine_metrics: None,
            updates: None,
            show_engine_metrics: false,
            messages_popover: Popover::new(cx),
            jobs_popover: Popover::new(cx),
            jobs_tick: None,
            review_label: None,
            repository: None,
            branch: None,
            shortcuts_open: false,
            shortcuts_query: String::new(),
            shortcuts_filter: None,
            seen_below: 0,
            shortcuts_focus: cx.focus_handle(),
            shortcuts_return_focus: None,
            terminal: None,
        }
    }

    pub fn attach_updates(&mut self, updates: Entity<AppUpdates>, cx: &mut Context<Self>) {
        cx.observe(&updates, |_, _, cx| cx.notify()).detach();
        self.updates = Some(updates);
    }

    fn update_chip(&self, cx: &App) -> Option<Stateful<Div>> {
        let updates = self.updates.clone()?;
        let label = updates.read(cx).chip_label()?;
        let chip = pressable(
            badge(label.clone(), BadgeTone::Info),
            FOOTER_UPDATE_ID,
            press(move |_, _, cx| updates.update(cx, |updates, cx| updates.open_dialog(cx))),
        );
        Some(named(chip, Role::Button, label))
    }

    pub fn trigger_focus(&self) -> &FocusHandle {
        &self.messages_popover.trigger_focus
    }

    pub fn shortcuts_focus(&self) -> &FocusHandle {
        &self.shortcuts_focus
    }

    pub fn shortcuts_open(&self) -> bool {
        self.shortcuts_open
    }

    pub fn shortcuts_query(&self) -> &str {
        &self.shortcuts_query
    }

    pub fn shortcuts_filter(&self) -> Option<&Entity<InputState>> {
        self.shortcuts_filter.as_ref().map(SearchInput::state)
    }

    fn open_shortcuts_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = SearchInput::new(
            copy::SHORTCUTS_FILTER_PLACEHOLDER,
            window,
            cx,
            |footer, query, _, cx| {
                footer.shortcuts_query = query;
                cx.notify();
            },
        );
        filter.focus(window, cx);
        self.shortcuts_filter = Some(filter);
    }

    pub fn profile_writer(&self) -> Option<ProfileWriterState> {
        self.profile_writer
    }

    pub fn toggle_messages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opening = !self.messages_popover.open;
        self.messages_popover.toggle(window, cx);
        if opening {
            self.seen_below = self.messages.read(cx).watermark();
        }
        cx.notify();
    }

    pub fn toggle_jobs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.jobs_popover.toggle(window, cx);
        self.jobs_tick = self.jobs_popover.open.then(|| Self::tick_jobs(cx));
        cx.notify();
    }

    fn tick_jobs(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(theme::JOBS_ELAPSED_TICK).await;
                let Some(footer) = this.upgrade() else {
                    return;
                };
                if !footer.update(cx, |footer, cx| footer.tick_open_jobs(cx)) {
                    return;
                }
            }
        })
    }

    fn tick_open_jobs(&mut self, cx: &mut Context<Self>) -> bool {
        if self.jobs_popover.open {
            cx.notify();
        }
        self.jobs_popover.open
    }

    pub fn review_label(&self) -> Option<&SharedString> {
        self.review_label.as_ref()
    }

    pub fn set_review_label(&mut self, label: Option<SharedString>, cx: &mut Context<Self>) {
        if self.review_label != label {
            self.review_label = label;
            cx.notify();
        }
    }

    pub fn set_branch(&mut self, branch: Option<FooterBranch>, cx: &mut Context<Self>) {
        if self.branch != branch {
            self.branch = branch;
            cx.notify();
        }
    }

    pub fn set_repository(&mut self, repository: Option<SharedString>, cx: &mut Context<Self>) {
        if self.repository != repository {
            self.repository = repository;
            cx.notify();
        }
    }

    pub fn set_terminal_summary(
        &mut self,
        summary: Option<TerminalFooterSummary>,
        cx: &mut Context<Self>,
    ) {
        if self.terminal != summary {
            self.terminal = summary;
            cx.notify();
        }
    }

    fn terminal_toggle_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let summary = self.terminal?;
        let label = match summary.tab_count {
            0 => SharedString::from(copy::TERMINAL_FOOTER_LABEL),
            count => SharedString::from(format!("{} ({count})", copy::TERMINAL_FOOTER_LABEL)),
        };
        let tab_count = summary.tab_count;
        let body = div()
            .flex()
            .items_center()
            .gap(px(theme::SPACE_4_PX))
            .w(px(theme::TERMINAL_FOOTER_BUTTON_WIDTH_PX))
            .child(icon_sized(IconName::Terminal, IconSize::Status, theme::palette().text_muted))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .debug_selector(move || terminal_footer_tab_count_id(tab_count))
                    .child(label),
            );
        let on_click: Option<ClickHandler> = summary.disabled_reason.is_none().then(|| {
            Box::new(cx.listener(|_, _: &ClickEvent, window, cx| {
                window.dispatch_action(Box::new(ToggleTerminalPanel), cx)
            })) as ClickHandler
        });
        let button = pressable(body, TERMINAL_FOOTER_TOGGLE_ID, on_click)
            .font_family(theme::MONO_FONT_FAMILY)
            .debug_selector(move || TERMINAL_FOOTER_TOGGLE_ID.to_owned());
        Some(match summary.disabled_reason {
            Some(reason) => button.hint(reason),
            None => button,
        })
    }

    pub fn toggle_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shortcuts_open = !self.shortcuts_open;
        self.shortcuts_query.clear();
        if self.shortcuts_open {
            self.messages_popover.open = false;
            self.jobs_popover.open = false;
            self.shortcuts_return_focus = window.focused(cx).filter(|focus| {
                *focus != self.messages_popover.panel_focus
                    && *focus != self.jobs_popover.panel_focus
            });
            self.open_shortcuts_filter(window, cx);
        } else {
            self.shortcuts_filter = None;
            match self.shortcuts_return_focus.take() {
                Some(previous) => window.focus(&previous, cx),
                None => window.blur(cx),
            }
        }
        cx.notify();
    }

    fn dismissable(
        panel: impl InteractiveElement + IntoElement,
        popover: &Popover,
        select: fn(&mut Self) -> &mut Popover,
        cx: &Context<Self>,
    ) -> AnyElement {
        panel
            .trap_focus(&popover.panel_focus)
            .on_escape(cx.listener(move |this, _: &KeyDownEvent, window, cx| {
                select(this).close_restoring_focus(window, cx);
                cx.notify();
            }))
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                select(this).close_on_outside(event);
                cx.notify();
            }))
            .into_any_element()
    }

    pub fn shortcuts_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == KEY_ESCAPE {
            self.toggle_shortcuts(window, cx);
        }
    }

    pub fn apply_profile_writer(
        &mut self,
        refreshed: Result<ProfileWriterState>,
        cx: &mut Context<Self>,
    ) {
        match refreshed {
            Ok(state) => {
                let changed = self.profile_writer != Some(state);
                let announce = match self.profile_writer {
                    None => state != ProfileWriterState::Alone,
                    Some(_) => changed,
                };
                self.messages.update(cx, |messages, cx| {
                    messages.dismiss_group(PROFILE_WRITER_REFRESH_GROUP, cx);
                    if announce {
                        messages.dismiss_group(PROFILE_WRITER_STATE_GROUP, cx);
                        let severity = match state {
                            ProfileWriterState::Unknown { .. } => MessageSeverity::Warning,
                            _ => MessageSeverity::Info,
                        };
                        messages.push_keyed_severity(
                            MessageKey {
                                group: PROFILE_WRITER_STATE_GROUP.to_owned(),
                                kind: MessageKind::ProfileWriterTransition,
                                code: None,
                            },
                            severity,
                            copy::profile_writer_transition(state),
                            None,
                            cx,
                        );
                    }
                });
                self.profile_writer = Some(state);
            }
            Err(error) => {
                let key = MessageKey {
                    group: PROFILE_WRITER_REFRESH_GROUP.to_owned(),
                    kind: MessageKind::ProfileWriterRefreshFailed,
                    code: None,
                };
                self.messages.update(cx, |messages, cx| {
                    messages.push_keyed(
                        key,
                        copy::PROFILE_WRITER_REFRESH_FAILED,
                        Some(error.to_string()),
                        cx,
                    );
                });
            }
        }
        cx.notify();
    }

    pub fn apply_engine_metrics(
        &mut self,
        refreshed: Result<Option<MetricsSnapshot>>,
        cx: &mut Context<Self>,
    ) {
        if !self.show_engine_metrics {
            return;
        }
        match refreshed {
            Ok(metrics) => {
                self.messages.update(cx, |messages, cx| {
                    messages.dismiss_group(ENGINE_METRICS_REFRESH_GROUP, cx);
                });
                self.engine_metrics = metrics;
            }
            Err(error) => {
                let key = MessageKey {
                    group: ENGINE_METRICS_REFRESH_GROUP.to_owned(),
                    kind: MessageKind::EngineMetricsRefreshFailed,
                    code: None,
                };
                self.messages.update(cx, |messages, cx| {
                    messages.push_keyed(
                        key,
                        copy::ENGINE_METRICS_REFRESH_FAILED,
                        Some(error.to_string()),
                        cx,
                    );
                });
            }
        }
        cx.notify();
    }

    pub fn set_show_engine_metrics(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_engine_metrics == show {
            return;
        }
        self.show_engine_metrics = show;
        if show {
            self.refresh_engine_metrics(cx);
            return;
        }
        self.engine_metrics = None;
        self.messages.update(cx, |messages, cx| {
            messages.dismiss_group(ENGINE_METRICS_REFRESH_GROUP, cx);
        });
        cx.notify();
    }

    fn refresh_engine_metrics(&self, cx: &mut Context<Self>) {
        if !self.show_engine_metrics {
            return;
        }
        let handle = self.dashboard.read(cx).runtime_handle();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let metrics = run_on(&handle, async {
                tokio::task::spawn_blocking(|| {
                    store::cache_engine_metrics(&workspace_runtime::app_data::app_data_dir()?)
                })
                .await
                .map_err(|error| Error::Ipc {
                    detail: format!("{}: {error}", copy::MANAGED_TASK_FAILED),
                })?
            })
            .await;
            if let Some(footer) = this.upgrade() {
                footer.update(cx, |footer, cx| footer.apply_engine_metrics(metrics, cx));
            }
        })
        .detach();
    }

    pub fn watch_profile_writer(&mut self, cx: &mut Context<Self>) {
        let handle = self.dashboard.read(cx).runtime_handle();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let Some(footer) = this.upgrade() else {
                    return;
                };
                let wanted = footer.update(cx, |footer, cx| {
                    footer.profile_writer.is_none() || any_window_visible(cx)
                });
                if wanted {
                    let refreshed =
                        run_on(&handle, async { Ok(derive_profile_writer_state(None).await) })
                            .await;
                    footer.update(cx, |footer, cx| footer.apply_profile_writer(refreshed, cx));
                    footer.update(cx, |footer, cx| footer.refresh_engine_metrics(cx));
                }
                cx.background_executor().timer(theme::PROFILE_WRITER_POLL_INTERVAL).await;
            }
        })
        .detach();
    }
}

pub(crate) fn any_window_visible(cx: &mut App) -> bool {
    cx.windows()
        .into_iter()
        .any(|handle| matches!(handle.update(cx, |_, window, _| window.is_visible()), Ok(true)))
}

impl Render for StatusFooter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let requested = self.messages.update(cx, |centre, _| centre.take_open_request());
        if requested && !self.messages_popover.open {
            self.toggle_messages(window, cx);
        }
        let centre = self.messages.read(cx);
        let messages_open = self.messages_popover.open;
        let watermark = if messages_open { centre.watermark() } else { self.seen_below };
        let rows = group_messages(centre.entries(), theme::MESSAGE_GROUP_WINDOW);
        let unread = MessageSeverity::ALL
            .map(|severity| (severity, unread_rows(&rows, watermark, severity)));
        let panel_max_height = f32::from(self.messages_popover.trigger_bounds.get().top())
            - theme::MESSAGE_POPOVER_GAP_PX
            - theme::MESSAGE_VIEWPORT_MARGIN_PX;
        let panel = messages_open.then(|| {
            let list = message_list(
                &rows,
                &self.messages,
                &self.messages_popover.panel_focus,
                panel_max_height.max(0.0),
                cx,
            );
            Self::dismissable(list, &self.messages_popover, |this| &mut this.messages_popover, cx)
        });
        let trigger = MessagesTrigger {
            unread,
            focus: self.messages_popover.trigger_focus.clone(),
            bounds: Rc::clone(&self.messages_popover.trigger_bounds),
            panel,
        };
        let dashboard = self.dashboard.read(cx);
        let state = StatusBarState {
            repository: repository_label(self.repository.as_deref()),
            review: self.review_label.clone(),
            branch: self.branch.clone(),
            unavailable: dashboard.footer_unavailable(),
            messages: messages_trigger(
                trigger,
                cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_messages(window, cx)),
            )
            .into_any_element(),
        };
        let jobs_entity = self.jobs.clone();
        let cancel_job: JobCanceller =
            Rc::new(move |id, cx: &mut App| jobs_entity.update(cx, |jobs, cx| jobs.cancel(id, cx)));
        let dashboard_entity = self.dashboard.clone();
        let open_job: JobOpener = Rc::new(move |path, cx: &mut App| {
            dashboard_entity.update(cx, |dashboard, cx| dashboard.open_path(path, cx))
        });
        let terminal_toggle = self.terminal_toggle_button(cx);
        let jobs = self.jobs.read(cx);
        let jobs_panel_element = self.jobs_popover.open.then(|| {
            let panel = jobs_panel(jobs, &cancel_job, &open_job).id(JOBS_PANEL_SELECTOR);
            Self::dismissable(panel, &self.jobs_popover, |this| &mut this.jobs_popover, cx)
        });
        let widgets = FooterWidgets {
            jobs: jobs_trigger(
                jobs,
                JobsTrigger {
                    open: self.jobs_popover.open,
                    focus: self.jobs_popover.trigger_focus.clone(),
                    bounds: Rc::clone(&self.jobs_popover.trigger_bounds),
                    panel: jobs_panel_element,
                },
                cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_jobs(window, cx)),
            ),
            profile_writer: self.profile_writer.and_then(profile_writer_badge),
            engine_metrics: self.engine_metrics.as_ref().map(engine_metrics_badge),
            terminal_toggle,
            update: self.update_chip(cx),
            shortcuts_label: cx.global::<ShortcutRegistry>().chord_label(OPEN_SHORTCUTS_ID),
            open_shortcuts: Box::new(
                cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_shortcuts(window, cx)),
            ),
        };
        v_flex().flex_none().child(status_bar(state, widgets))
    }
}
