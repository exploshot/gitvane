use gpui::prelude::*;
use gpui::{AnyElement, Div, FontWeight, SharedString, div, px, rgb};

use crate::atoms::{SurfaceVariant, meta_text, muted_text, status_dot, surface};
use crate::element_ids::INSIGHTS_SKELETON_SELECTOR;
use crate::theme;

pub enum PanelState {
    Ready(AnyElement),
    Loading(&'static str),
    Pending(AnyElement),
    Empty(&'static str),
    Unavailable(&'static str),
}

pub struct PanelHeader {
    pub title: &'static str,
    pub range: Option<String>,
    pub extras: Vec<AnyElement>,
}

impl PanelState {
    fn dot(&self) -> u32 {
        let palette = theme::palette();
        match self {
            Self::Ready(_) => palette.success,
            Self::Loading(_) | Self::Pending(_) => palette.warning,
            Self::Empty(_) | Self::Unavailable(_) => palette.text_muted,
        }
    }

    fn body(self) -> AnyElement {
        match self {
            Self::Ready(body) | Self::Pending(body) => body,
            Self::Loading(note) => div()
                .debug_selector(|| INSIGHTS_SKELETON_SELECTOR.to_owned())
                .flex()
                .flex_col()
                .gap_2()
                .child(skeleton())
                .child(meta_text(note))
                .into_any_element(),
            Self::Empty(line) | Self::Unavailable(line) => div()
                .min_h(px(theme::INSIGHTS_STATE_HEIGHT_PX))
                .flex()
                .items_center()
                .justify_center()
                .child(muted_text(line))
                .into_any_element(),
        }
    }
}

pub fn dashboard_panel(selector: &'static str, header: PanelHeader, state: PanelState) -> Div {
    let dot = state.dot();
    let range = header.range.map(|range| meta_text(SharedString::from(range)));
    let title = div()
        .flex()
        .items_center()
        .gap_2()
        .w_full()
        .child(status_dot(dot))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .child(SharedString::from(header.title)),
        )
        .child(
            div().ml_auto().flex().items_center().gap_2().children(header.extras).children(range),
        )
        .into_any_element();
    panel(selector, title, Some(state.body()))
}

pub fn panel_title(title: &'static str, extras: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .w_full()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .child(SharedString::from(title)),
        )
        .child(div().ml_auto().flex().items_center().gap_2().children(extras))
        .into_any_element()
}

pub fn panel(selector: &'static str, header: AnyElement, body: Option<AnyElement>) -> Div {
    let has_body = body.is_some();
    surface(SurfaceVariant::Standard)
        .debug_selector(move || selector.to_owned())
        .size_full()
        .child(
            div()
                .flex()
                .items_center()
                .flex_none()
                .h(px(theme::INSIGHTS_PANEL_TITLE_HEIGHT_PX))
                .px(px(theme::INSIGHTS_PANEL_PADDING_PX))
                .when(has_body, |header| {
                    header.border_b_1().border_color(rgb(theme::palette().panel_border))
                })
                .child(header),
        )
        .children(body.map(|body| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .p(px(theme::INSIGHTS_PANEL_PADDING_PX))
                .child(body)
        }))
}

pub fn skeleton() -> AnyElement {
    div()
        .w_full()
        .h(px(theme::INSIGHTS_SKELETON_HEIGHT_PX))
        .rounded_md()
        .bg(rgb(theme::palette().surface_raised))
        .into_any_element()
}

pub fn dashboard_row(stacked: bool, items: Vec<(f32, AnyElement)>) -> Div {
    let filled: f32 = items.iter().map(|(span, _)| span).sum();
    let rest = theme::INSIGHTS_SPAN_FULL - filled;
    let filler = (!stacked && rest > 0.0).then(|| (rest, div().into_any_element()));
    div()
        .w_full()
        .flex()
        .gap(px(theme::INSIGHTS_GRID_GAP_PX))
        .when(stacked, |row| row.flex_col())
        .children(items.into_iter().chain(filler).map(|(span, item)| {
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .when(stacked, |cell| cell.w_full())
                .when(!stacked, |cell| {
                    cell.flex_basis(px((span - 1.0) * theme::INSIGHTS_GRID_GAP_PX)).flex_grow(span)
                })
                .child(item)
        }))
}
