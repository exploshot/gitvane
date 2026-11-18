use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, FontWeight, SharedString, Window, div, rgb};

use crate::atoms::pressable;
use crate::element_ids::{summary_tab_id, summary_tab_selector};
use crate::model::SummaryTabView;
use crate::theme;

pub fn summary_tab(
    tab: &SummaryTabView,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let selector = summary_tab_selector(tab.filter);
    let background = if tab.selected {
        theme::palette().accent_bg.rgba()
    } else {
        rgb(theme::palette().panel_background)
    };
    let content = div()
        .flex()
        .flex_col()
        .px_3()
        .py_1()
        .rounded_md()
        .bg(background)
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .text_color(rgb(theme::palette().text_secondary))
                        .child(SharedString::from(tab.label)),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(SharedString::from(tab.count.clone())),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme::palette().text_muted))
                .child(SharedString::from(tab.detail.clone())),
        );
    let button = pressable(content, summary_tab_id(tab.filter), tab.enabled, on_click);
    div().debug_selector(move || selector).child(button)
}
