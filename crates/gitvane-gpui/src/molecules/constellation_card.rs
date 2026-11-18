use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::copy;
use crate::element_ids::constellation_card_id;
use crate::model::{ConstellationNode, DetailLevel, NodeProgress, Rect};
use crate::theme;

pub struct ConstellationCard<'a> {
    pub index: usize,
    pub node: &'a ConstellationNode,
    pub level: DetailLevel,
    pub progress: Option<NodeProgress>,
    pub selected: bool,
    pub rect: Rect,
}

fn progress_bar(progress: Option<NodeProgress>) -> Div {
    let palette = theme::palette();
    let fraction = progress.map(|progress| progress.fraction());
    div()
        .flex_none()
        .w_full()
        .h(px(theme::CANVAS_PROGRESS_HEIGHT_PX))
        .bg(rgb(palette.border))
        .children(
            fraction
                .filter(|fraction| *fraction > 0.0)
                .map(|fraction| div().h_full().w(gpui::relative(fraction)).bg(rgb(palette.accent))),
        )
}

fn body(props: &ConstellationCard<'_>) -> Div {
    let palette = theme::palette();
    let name = div()
        .min_w_0()
        .truncate()
        .text_sm()
        .text_color(rgb(palette.text))
        .child(SharedString::from(props.node.name().to_owned()));
    let counts = || {
        div().text_xs().text_color(rgb(palette.text_muted)).child(SharedString::from(
            copy::constellation_counts(props.node.sections, props.node.hunks),
        ))
    };
    let path = || {
        div()
            .min_w_0()
            .truncate()
            .text_xs()
            .text_color(rgb(palette.text_faint))
            .child(SharedString::from(props.node.path.clone()))
    };
    match props.level {
        DetailLevel::Far => div().flex().flex_col().justify_center().flex_1().child(name),
        DetailLevel::Mid => div()
            .flex()
            .flex_col()
            .gap(px(theme::CANVAS_CARD_GAP_PX))
            .flex_1()
            .child(name)
            .child(path())
            .child(counts()),
        DetailLevel::Near => div()
            .flex()
            .flex_col()
            .gap(px(theme::CANVAS_CARD_GAP_PX))
            .flex_1()
            .child(name)
            .child(counts()),
    }
}

pub fn constellation_card(props: &ConstellationCard<'_>) -> Div {
    let palette = theme::palette();
    let selector = constellation_card_id(props.index);
    div()
        .debug_selector(move || selector.clone())
        .absolute()
        .left(px(props.rect.x))
        .top(px(props.rect.y))
        .w(px(props.rect.width))
        .h(px(props.rect.height))
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(theme::CANVAS_CARD_RADIUS_PX))
        .border_1()
        .border_color(rgb(if props.selected { palette.accent } else { palette.border }))
        .bg(rgb(palette.surface_raised))
        .child(
            div().flex().flex_1().min_h_0().p(px(theme::CANVAS_CARD_PADDING_PX)).child(body(props)),
        )
        .child(progress_bar(props.progress))
}
