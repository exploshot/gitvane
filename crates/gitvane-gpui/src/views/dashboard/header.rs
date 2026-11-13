use gpui::prelude::*;
use gpui::{Context, Div, div};

use crate::atoms::heading;
use crate::copy;
use crate::views::DashboardView;

impl DashboardView {
    pub(super) fn render_header(&self, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(heading(copy::WORKSPACE_TITLE))
            .child(div().flex().items_center().gap_3().child(self.render_summary(cx)))
    }
}
