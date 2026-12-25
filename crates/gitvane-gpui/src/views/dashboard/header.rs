use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, div, px};

use crate::atoms::{ButtonKind, TooltipExt, button, heading, input_field, press, press_if};
use crate::copy;
use crate::element_ids::{
    DASHBOARD_CLONE_ID, OPEN_REPOSITORY_ID, REFRESH_ACTION_ID, SEARCH_FIELD_SELECTOR,
};
use crate::theme;
use crate::views::{DashboardEvent, DashboardView};

impl DashboardView {
    pub(super) fn render_search(&self) -> Div {
        div()
            .debug_selector(|| SEARCH_FIELD_SELECTOR.to_owned())
            .min_w(px(theme::SEARCH_FIELD_MIN_WIDTH_PX))
            .children(self.search().map(|search| input_field(search.state())))
    }

    pub(super) fn render_header(&self, cx: &Context<Self>) -> Div {
        let refreshing = self.model.refreshing;
        let without_repositories = self.without_repositories();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(heading(copy::TAB_DASHBOARD))
            .child(
                layout::inline(layout::LOOSE)
                    .child(self.render_search())
                    .child(
                        button(
                            ButtonKind::Secondary,
                            REFRESH_ACTION_ID,
                            copy::DASHBOARD_FETCH_ALL,
                            press_if(
                                !refreshing && !without_repositories,
                                cx.listener(|this, _: &ClickEvent, _, _| this.user_refresh()),
                            ),
                        )
                        .when(without_repositories, |fetch| fetch.hint(copy::NO_REPOSITORY_REASON)),
                    )
                    .child(button(
                        ButtonKind::Secondary,
                        DASHBOARD_CLONE_ID,
                        copy::SOURCE_CLONE,
                        press(cx.listener(|_, _: &ClickEvent, _, cx| {
                            cx.emit(DashboardEvent::OpenClone)
                        })),
                    ))
                    .child(button(
                        ButtonKind::Primary,
                        OPEN_REPOSITORY_ID,
                        copy::OPEN_REPOSITORY,
                        press(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_and_open(cx))),
                    )),
            )
    }
}
