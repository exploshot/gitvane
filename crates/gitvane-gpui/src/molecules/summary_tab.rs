use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, FontWeight, SharedString, Window, div, rgb};

use crate::atoms::muted_text;
use crate::element_ids::{summary_tab_id, summary_tab_selector};
use crate::model::SummaryTabView;
use crate::theme;

pub fn summary_tab(
    tab: &SummaryTabView,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let selector = summary_tab_selector(tab.filter);
    let button = div()
        .id(summary_tab_id(tab.filter))
        .flex()
        .flex_col()
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(if tab.selected { theme::TEXT_MUTED } else { theme::BORDER }))
        .bg(rgb(if tab.selected { theme::SURFACE_RAISED } else { theme::SURFACE }))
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
        )
        .when(tab.enabled, |button| button.cursor_pointer().on_click(on_click))
        .when(!tab.enabled, |button| button.opacity(theme::DISABLED_OPACITY));
    div().debug_selector(move || selector).child(button)
}
