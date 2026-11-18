use gpui::{ClickEvent, Context, Div};
use workspace_runtime::dashboard_filter::RecentScope;

use crate::atoms::ClickHandler;
use crate::molecules::pull_request_summary;
use crate::organisms::attention_panel;
use crate::views::{DashboardEvent, DashboardView};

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

    pub(super) fn render_pull_request_summary(&self, cx: &Context<Self>) -> Option<Div> {
        let counts = self.pull_requests.as_ref()?.read(cx).summary_counts()?;
        let on_open: ClickHandler = Box::new(
            cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(DashboardEvent::ShowPullRequests)),
        );
        Some(pull_request_summary(counts, on_open))
    }
}
