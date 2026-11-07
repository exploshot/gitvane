use gpui::{ClickEvent, Context, Div};

use crate::organisms::attention_panel;
use crate::views::DashboardView;

impl DashboardView {
    pub(super) fn render_attention(&self, cx: &Context<Self>) -> Div {
        attention_panel(self.model.attention, &self.model.groups, |item| {
            let path = item.path.clone();
            let kind = item.kind;
            Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.run_attention_action(kind, path.clone(), cx);
            }))
        })
    }
}
