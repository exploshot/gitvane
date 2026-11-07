use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, div};

use crate::atoms::{action_button, heading};
use crate::copy;
use crate::element_ids::{OPEN_REPOSITORY_ACTION_ID, OPEN_REPOSITORY_ACTION_SELECTOR};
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
            .child(div().flex().items_center().gap_3().child(self.render_summary(cx)).child(
                div().debug_selector(|| OPEN_REPOSITORY_ACTION_SELECTOR.to_owned()).child(
                    action_button(
                        OPEN_REPOSITORY_ACTION_ID,
                        copy::OPEN_REPOSITORY,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.pick_and_open(cx)),
                    ),
                ),
            ))
    }
}
