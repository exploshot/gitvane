use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Window, div, rgb};
use workspace_runtime::dashboard_view::ViewFilter;

use crate::element_ids::SUMMARY_TABS_SELECTOR;
use crate::model::SummaryTabView;
use crate::molecules::summary_tab;
use crate::theme;

pub type SummaryTabHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub fn summary_tabs(
    tabs: &[SummaryTabView],
    on_select: impl Fn(ViewFilter) -> SummaryTabHandler,
) -> Div {
    div()
        .debug_selector(|| SUMMARY_TABS_SELECTOR.to_owned())
        .flex()
        .gap_0p5()
        .p_0p5()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::PANEL_BORDER))
        .bg(rgb(theme::PANEL_BACKGROUND))
        .children(tabs.iter().map(|tab| {
            let handler = on_select(tab.filter);
            summary_tab(tab, move |event, window, cx| handler(event, window, cx))
        }))
}
