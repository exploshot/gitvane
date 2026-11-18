use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{meta_text, pressable};
use crate::copy;
use crate::element_ids::flow_step_id;
use crate::model::StepCard;
use crate::theme;

pub fn flow_step_connector(indent: bool) -> Div {
    let palette = theme::palette();
    let line = div()
        .w(px(theme::FLOW_STEP_CONNECTOR_WIDTH_PX))
        .h(px(theme::FLOW_STEP_CONNECTOR_HEIGHT_PX))
        .bg(rgb(palette.border));
    div()
        .flex()
        .pl(px(theme::FLOW_STEP_CONNECTOR_OFFSET_PX))
        .when(indent, |row| row.ml(px(theme::FLOW_STEP_BRANCH_INDENT_PX)))
        .child(line)
}

pub fn flow_step_card(
    card: &StepCard,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let id = flow_step_id(&card.id);
    let selector = id.clone();
    let meta = [Some(card.kind), card.role.as_deref(), card.runner.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(copy::FLOW_RUN_SEPARATOR);
    let body = div()
        .debug_selector(move || selector.to_string())
        .flex()
        .items_start()
        .gap_2()
        .p(px(theme::FLOW_STEP_CARD_PADDING_PX))
        .max_w(px(theme::FLOW_STEP_CARD_MAX_WIDTH_PX))
        .rounded(px(theme::FLOW_STEP_CARD_RADIUS_PX))
        .border_1()
        .border_color(rgb(if selected { palette.accent } else { palette.border }))
        .bg(if selected { palette.accent_bg.rgba() } else { rgb(palette.surface) })
        .when(card.branch, |row| row.ml(px(theme::FLOW_STEP_BRANCH_INDENT_PX)))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(theme::FLOW_STEP_BADGE_PX))
                .rounded_full()
                .bg(rgb(palette.surface_raised))
                .text_size(px(theme::REF_ROW_COUNTER_TEXT_PX))
                .child(SharedString::from(card.index.to_string())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .text_sm()
                .child(div().truncate().child(SharedString::from(card.label.clone())))
                .child(meta_text(SharedString::from(meta)))
                .children(card.condition.clone().map(|text| meta_text(SharedString::from(text)))),
        );
    pressable(body, id, true, on_click)
}
