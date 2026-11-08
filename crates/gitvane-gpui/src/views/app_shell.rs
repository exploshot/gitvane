use gpui::prelude::*;
use gpui::{Context, Entity, Render, Window, div, rgb};

use crate::messages::MessageCentre;
use crate::organisms::{icon_rail, tab_strip};
use crate::theme;
use crate::views::{DashboardView, StatusFooter};

pub struct AppShell {
    dashboard: Entity<DashboardView>,
    messages: Entity<MessageCentre>,
    footer: Entity<StatusFooter>,
}

impl AppShell {
    pub fn new(
        dashboard: Entity<DashboardView>,
        messages: Entity<MessageCentre>,
        cx: &mut Context<Self>,
    ) -> Self {
        let footer_dashboard = dashboard.clone();
        let footer = cx.new(|cx| StatusFooter::new(messages.clone(), footer_dashboard, cx));
        Self { dashboard, messages, footer }
    }

    pub fn footer(&self) -> &Entity<StatusFooter> {
        &self.footer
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
            .child(self.footer.clone())
    }
}
