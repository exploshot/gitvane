use gpui::prelude::*;
use gpui::{Context, Entity, Render, Window, div, rgb};

use crate::messages::MessageCentre;
use crate::organisms::{icon_rail, tab_strip};
use crate::theme;
use crate::views::DashboardView;

pub struct AppShell {
    dashboard: Entity<DashboardView>,
    messages: Entity<MessageCentre>,
}

impl AppShell {
    pub fn new(dashboard: Entity<DashboardView>, messages: Entity<MessageCentre>) -> Self {
        Self { dashboard, messages }
    }
}

impl Render for AppShell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme::BACKGROUND))
            .text_color(rgb(theme::TEXT))
            .child(tab_strip())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(icon_rail())
                    .child(div().flex_1().min_w_0().child(self.dashboard.clone())),
            )
            .child(self.messages.clone())
    }
}
