use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, div};

use crate::atoms::{action_button, heading};
use crate::copy;
use crate::element_ids::{
    OPEN_REPOSITORY_ACTION_ID, OPEN_REPOSITORY_ACTION_SELECTOR, REFRESH_ACTION_ID,
    REFRESH_ACTION_SELECTOR,
};
use crate::views::DashboardView;

impl DashboardView {
    pub(super) fn render_header(&self, cx: &Context<Self>) -> Div {
        let refreshing = self.model.refreshing;
        div().flex().items_center().justify_between().child(heading(copy::WORKSPACE_TITLE)).child(
            div()
                .flex()
                .gap_2()
                .child(div().debug_selector(|| REFRESH_ACTION_SELECTOR.to_owned()).child(
                    action_button(
                        REFRESH_ACTION_ID,
                        if refreshing { copy::REFRESHING } else { copy::REFRESH },
                        !refreshing,
                        cx.listener(|this, _: &ClickEvent, _, _| this.runtime.refresh()),
                    ),
                ))
                .child(div().debug_selector(|| OPEN_REPOSITORY_ACTION_SELECTOR.to_owned()).child(
                    action_button(
                        OPEN_REPOSITORY_ACTION_ID,
                        copy::OPEN_REPOSITORY,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.pick_and_open(cx)),
                    ),
                )),
        )
    }
}
