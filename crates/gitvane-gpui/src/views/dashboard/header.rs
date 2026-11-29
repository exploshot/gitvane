use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, SharedString, div, px};
use workspace_runtime::dashboard_view::DashboardSummary;

use crate::atoms::{ButtonKind, button, heading, input_field, meta_text};
use crate::copy;
use crate::element_ids::{OPEN_REPOSITORY_ID, REFRESH_ACTION_ID, SEARCH_FIELD_SELECTOR};
use crate::theme;
use crate::views::DashboardView;

impl DashboardView {
    pub(super) fn render_search(&self) -> Div {
        div()
            .debug_selector(|| SEARCH_FIELD_SELECTOR.to_owned())
            .min_w(px(theme::SEARCH_FIELD_MIN_WIDTH_PX))
            .children(self.search().map(|search| input_field(search.state())))
    }

    fn render_subtitle(&self) -> Option<Div> {
        let summary = DashboardSummary::from_snapshot(&self.snapshot);
        (summary.total > 0).then(|| {
            meta_text(SharedString::from(copy::repositories_checked(summary.ready, summary.total)))
        })
    }

    pub(super) fn render_header(&self, cx: &Context<Self>) -> Div {
        let refreshing = self.model.refreshing;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(heading(copy::TAB_DASHBOARD))
                    .children(self.render_subtitle()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(self.render_search())
                    .child(button(
                        ButtonKind::Secondary,
                        REFRESH_ACTION_ID,
                        copy::DASHBOARD_FETCH_ALL,
                        !refreshing,
                        cx.listener(|this, _: &ClickEvent, _, _| {
                            this.user_refresh = true;
                            this.runtime.refresh();
                        }),
                    ))
                    .child(button(
                        ButtonKind::Primary,
                        OPEN_REPOSITORY_ID,
                        copy::OPEN_REPOSITORY,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.pick_and_open(cx)),
                    )),
            )
    }
}
