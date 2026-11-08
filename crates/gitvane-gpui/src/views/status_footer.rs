use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Bounds, ClickEvent, Context, Entity, FocusHandle, KeyDownEvent, MouseDownEvent, Pixels, Render,
    Window, div,
};

use crate::element_ids::KEY_ESCAPE;
use crate::messages::{MessageCentre, MessageSeverity};
use crate::model::group_messages;
use crate::molecules::{MessagesTrigger, messages_trigger};
use crate::organisms::{StatusBarState, message_list, repository_label, status_bar};
use crate::theme;
use crate::views::DashboardView;

pub struct StatusFooter {
    messages: Entity<MessageCentre>,
    dashboard: Entity<DashboardView>,
    messages_open: bool,
    seen_below: u64,
    trigger_focus: FocusHandle,
    panel_focus: FocusHandle,
    trigger_bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl StatusFooter {
    pub fn new(
        messages: Entity<MessageCentre>,
        dashboard: Entity<DashboardView>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&messages, |_, _, cx| cx.notify()).detach();
        cx.observe(&dashboard, |_, _, cx| cx.notify()).detach();
        Self {
            messages,
            dashboard,
            messages_open: false,
            seen_below: 0,
            trigger_focus: cx.focus_handle(),
            panel_focus: cx.focus_handle(),
            trigger_bounds: Rc::new(Cell::new(Bounds::default())),
        }
    }

    pub fn trigger_focus(&self) -> &FocusHandle {
        &self.trigger_focus
    }

    pub fn messages_open(&self) -> bool {
        self.messages_open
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
}

impl Render for StatusFooter {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let centre = self.messages.read(cx);
        let watermark = if self.messages_open { centre.watermark() } else { self.seen_below };
        let unread =
            MessageSeverity::ALL.map(|severity| (severity, centre.unread(watermark, severity)));
        let panel = self.messages_open.then(|| {
            message_list(&group_messages(centre.entries(), theme::MESSAGE_GROUP_WINDOW), &self.messages)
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
        div().flex().flex_col().flex_none().child(status_bar(state))
    }
}
