use gpui::{ClickEvent, Context, Div};

use crate::organisms::{SummaryTabHandler, summary_tabs};
use crate::views::DashboardView;

impl DashboardView {
    pub(super) fn render_summary(&self, cx: &Context<Self>) -> Div {
        summary_tabs(&self.model.tabs, |filter| {
            let handler: SummaryTabHandler =
                Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.select_filter(filter, cx);
                }));
            handler
        })
    }
}
