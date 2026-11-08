use gpui::{ClickEvent, Context, Div};
use workspace_runtime::dashboard_filter::RecentScope;

use crate::atoms::ClickHandler;
use crate::organisms::attention_panel;
use crate::views::DashboardView;

impl DashboardView {
    pub(super) fn render_attention(&self, cx: &Context<Self>) -> Div {
        let on_status: ClickHandler = Box::new(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.show_scope(RecentScope::StatusIssues, cx);
        }));
        attention_panel(
            self.model.attention,
            &self.model.groups,
            self.model.status_issue_count,
            self.model.checking,
            on_status,
            |item| {
                let path = item.path.clone();
                let kind = item.kind;
                Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.run_attention_action(kind, path.clone(), cx);
                }))
            },
        )
    }
}
