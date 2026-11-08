use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AsyncApp, Bounds, ClickEvent, Context, Entity, FocusHandle, KeyDownEvent, MouseDownEvent,
    Pixels, Render, WeakEntity, Window, div,
};
use shared_errors::Result;
use shared_types::profile_writer::ProfileWriterState;
use workspace_runtime::profile_writer::derive_profile_writer_state;

use crate::atoms::edited_query;
use crate::copy;
use crate::element_ids::KEY_ESCAPE;
use crate::jobs::BackgroundJobs;
use crate::messages::{MessageCentre, MessageKey, MessageKind, MessageSeverity};
use crate::model::group_messages;
use crate::molecules::{MessagesTrigger, messages_trigger, profile_writer_badge};
use crate::organisms::{
    FooterWidgets, StatusBarState, jobs_panel, jobs_trigger, message_list, repository_label,
    status_bar,
};
use crate::runtime::run_on;
use crate::shortcuts::ShortcutRegistry;
use crate::theme;
use crate::views::DashboardView;

const PROFILE_WRITER_GROUP: &str = "profile-writer";

pub struct StatusFooter {
    messages: Entity<MessageCentre>,
    dashboard: Entity<DashboardView>,
    jobs: Entity<BackgroundJobs>,
    registry: ShortcutRegistry,
    profile_writer: Option<ProfileWriterState>,
    messages_open: bool,
    jobs_open: bool,
    shortcuts_open: bool,
    shortcuts_query: String,
    seen_below: u64,
    trigger_focus: FocusHandle,
    panel_focus: FocusHandle,
    shortcuts_focus: FocusHandle,
    trigger_bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl StatusFooter {
    pub fn new(
        messages: Entity<MessageCentre>,
        dashboard: Entity<DashboardView>,
        registry: ShortcutRegistry,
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
            registry,
            profile_writer: None,
            messages_open: false,
            jobs_open: false,
            shortcuts_open: false,
            shortcuts_query: String::new(),
            seen_below: 0,
            trigger_focus: cx.focus_handle(),
            panel_focus: cx.focus_handle(),
            shortcuts_focus: cx.focus_handle(),
            trigger_bounds: Rc::new(Cell::new(Bounds::default())),
        }
    }

    pub fn trigger_focus(&self) -> &FocusHandle {
        &self.trigger_focus
    }

    pub fn shortcuts_focus(&self) -> &FocusHandle {
        &self.shortcuts_focus
    }

    pub fn messages_open(&self) -> bool {
        self.messages_open
    }

    pub fn jobs_open(&self) -> bool {
        self.jobs_open
    }

    pub fn shortcuts_open(&self) -> bool {
        self.shortcuts_open
    }

    pub fn shortcuts_query(&self) -> &str {
        &self.shortcuts_query
    }

    pub fn registry(&self) -> &ShortcutRegistry {
        &self.registry
    }

    pub fn profile_writer(&self) -> Option<ProfileWriterState> {
        self.profile_writer
    }

    pub fn toggle_messages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.messages_open {
            self.close_messages(window, cx);
        } else {
            self.open_messages(window, cx);
        }
    }

    fn open_messages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.messages_open = true;
        self.seen_below = self.messages.read(cx).watermark();
        window.focus(&self.panel_focus, cx);
        cx.notify();
    }

    fn close_messages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.messages_open = false;
        window.focus(&self.trigger_focus, cx);
        cx.notify();
    }

    fn dismiss_outside(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.trigger_bounds.get().contains(&event.position) {
            self.close_messages(window, cx);
        }
    }

    fn panel_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == KEY_ESCAPE {
            self.close_messages(window, cx);
        }
    }

    pub fn toggle_jobs(&mut self, cx: &mut Context<Self>) {
        self.jobs_open = !self.jobs_open;
        cx.notify();
    }

    pub fn toggle_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shortcuts_open = !self.shortcuts_open;
        self.shortcuts_query.clear();
        if self.shortcuts_open {
            window.focus(&self.shortcuts_focus, cx);
        }
        cx.notify();
    }

    pub fn shortcuts_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == KEY_ESCAPE {
            self.toggle_shortcuts(window, cx);
        } else if let Some(query) = edited_query(&self.shortcuts_query, &event.keystroke) {
            self.shortcuts_query = query;
            cx.notify();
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
                self.messages.update(cx, |messages, cx| {
                    messages.dismiss_group(PROFILE_WRITER_GROUP, cx);
                    match state {
                        ProfileWriterState::Unknown { cause } if changed => {
                            messages.push(copy::profile_writer_unknown(cause), None, cx);
                        }
                        _ => {}
                    }
                });
                self.profile_writer = Some(state);
            }
            Err(error) => {
                let key = MessageKey {
                    group: PROFILE_WRITER_GROUP.to_owned(),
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

    pub fn watch_profile_writer(&mut self, cx: &mut Context<Self>) {
        let handle = self.dashboard.read(cx).runtime_handle();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let refreshed =
                    run_on(&handle, async { Ok(derive_profile_writer_state(None).await) }).await;
                let Some(footer) = this.upgrade() else {
                    return;
                };
                footer.update(cx, |footer, cx| footer.apply_profile_writer(refreshed, cx));
                cx.background_executor().timer(theme::PROFILE_WRITER_POLL_INTERVAL).await;
            }
        })
        .detach();
    }
}

impl Render for StatusFooter {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let centre = self.messages.read(cx);
        let watermark = if self.messages_open { centre.watermark() } else { self.seen_below };
        let unread =
            MessageSeverity::ALL.map(|severity| (severity, centre.unread(watermark, severity)));
        let panel = self.messages_open.then(|| {
            message_list(
                &group_messages(centre.entries(), theme::MESSAGE_GROUP_WINDOW),
                &self.messages,
            )
            .track_focus(&self.panel_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.panel_key(event, window, cx)
            }))
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                this.dismiss_outside(event, window, cx)
            }))
            .into_any_element()
        });
        let trigger = MessagesTrigger {
            unread,
            focus: self.trigger_focus.clone(),
            bounds: Rc::clone(&self.trigger_bounds),
            panel,
        };
        let dashboard = self.dashboard.read(cx);
        let state = StatusBarState {
            repository: repository_label(dashboard.filter().current.as_deref()),
            branch: dashboard.footer_branch(),
            messages: messages_trigger(
                trigger,
                cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_messages(window, cx)),
            )
            .into_any_element(),
        };
        let jobs = self.jobs.read(cx);
        let jobs_list = self.jobs_open.then(|| jobs_panel(jobs));
        let widgets = FooterWidgets {
            jobs: jobs_trigger(
                jobs,
                self.jobs_open,
                cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_jobs(cx)),
            ),
            profile_writer: self.profile_writer.map(profile_writer_badge),
            shortcuts_label: self.registry.open_shortcuts_label(),
            open_shortcuts: Box::new(
                cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_shortcuts(window, cx)),
            ),
        };
        div().flex().flex_col().flex_none().children(jobs_list).child(status_bar(state, widgets))
    }
}
