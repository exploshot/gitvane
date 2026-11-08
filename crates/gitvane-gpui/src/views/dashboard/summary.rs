use gpui::{ClickEvent, Context, Div};

use crate::atoms::ClickHandler;
use crate::organisms::summary_tabs;
use crate::views::DashboardView;

impl DashboardView {
    pub(super) fn render_summary(&self, cx: &Context<Self>) -> Div {
        summary_tabs(&self.model.tabs, |filter| {
            let handler: ClickHandler =
                Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.select_filter(filter, cx);
                }));
            handler
        })
    }
}
