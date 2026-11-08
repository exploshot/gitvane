use gpui::prelude::*;
use gpui::{ClickEvent, Context, Entity, Render, Window, div};

use crate::messages::MessageCentre;
use crate::organisms::{StatusBarState, message_list, repository_label, status_bar};
use crate::views::DashboardView;

pub struct StatusFooter {
    messages: Entity<MessageCentre>,
    dashboard: Entity<DashboardView>,
    messages_open: bool,
    seen_messages: usize,
}

impl StatusFooter {
    pub fn new(
        messages: Entity<MessageCentre>,
        dashboard: Entity<DashboardView>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&messages, |_, _, cx| cx.notify()).detach();
        cx.observe(&dashboard, |_, _, cx| cx.notify()).detach();
        Self { messages, dashboard, messages_open: false, seen_messages: 0 }
    }

    pub fn messages_open(&self) -> bool {
        self.messages_open
    }

    pub fn toggle_messages(&mut self, cx: &mut Context<Self>) {
        self.messages_open = !self.messages_open;
        if self.messages_open {
            self.seen_messages = self.messages.read(cx).entries().len();
        }
        cx.notify();
    }
}

impl Render for StatusFooter {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = self.messages.read(cx).entries();
        let seen = if self.messages_open { entries.len() } else { self.seen_messages };
        let repository = repository_label(self.dashboard.read(cx).filter().current.as_deref());
        let list = self.messages_open.then(|| message_list(entries));
        let state =
            StatusBarState { repository, unread_messages: entries.len().saturating_sub(seen) };
        let bar =
            status_bar(state, cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_messages(cx)));
        div().flex().flex_col().flex_none().children(list).child(bar)
    }
}
