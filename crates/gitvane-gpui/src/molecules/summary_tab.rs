use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, FontWeight, SharedString, Window, div};

use crate::atoms::{muted_text, pressable, tab_pill};
use crate::element_ids::{summary_tab_id, summary_tab_selector};
use crate::model::SummaryTabView;

pub fn summary_tab(
    tab: &SummaryTabView,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let selector = summary_tab_selector(tab.filter);
    let content = tab_pill(div().flex().flex_col(), tab.selected)
        .child(div().text_sm().child(SharedString::from(tab.label)))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(SharedString::from(tab.count.clone())),
                )
                .child(muted_text(SharedString::from(tab.detail.clone()))),
        );
    let button = pressable(content, summary_tab_id(tab.filter), tab.enabled, on_click);
    div().debug_selector(move || selector).child(button)
}
