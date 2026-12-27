use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{ClickHandler, hover_wash, meta_text, pressable, selected_wash};
use crate::copy::About;
use crate::element_ids::info_hint_id;
use crate::molecules::explained_title;
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn radio(selected: bool) -> Div {
    let palette = theme::palette();
    let edge = if selected { palette.accent } else { palette.control_border };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::RADIO_SIZE_PX))
        .rounded_full()
        .border_1()
        .border_color(rgb(edge))
        .when(selected, |ring| {
            ring.child(div().size(px(theme::RADIO_DOT_PX)).rounded_full().bg(rgb(palette.accent)))
        })
}

fn titled(
    label: SharedString,
    id: &SharedString,
    about: Option<(&'static str, &'static About)>,
) -> Div {
    let name = div().type_primary().child(label);
    match about {
        Some((title, about)) => explained_title(name, info_hint_id(id), title, about),
        None => name,
    }
}

fn row(
    id: SharedString,
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    selected: bool,
    on_click: Option<ClickHandler>,
    about: Option<(&'static str, &'static About)>,
) -> Stateful<Div> {
    let selector = id.clone();
    let enabled = on_click.is_some();
    let row = pressable(
        selected_wash(
            layout::inline(px(theme::SPACE_12_PX))
                .w_full()
                .px(px(theme::SPACE_12_PX))
                .py(px(theme::SPACE_8_PX))
                .rounded(px(theme::RADIUS_MD_PX)),
            selected,
        )
        .child(radio(selected))
        .child(
            v_flex()
                .min_w_0()
                .child(titled(label.into(), &id, about))
                .children(detail.map(meta_text)),
        ),
        id,
        on_click.map(|handler| -> ClickHandler {
            Box::new(move |event, window, cx| {
                if !selected {
                    handler(event, window, cx);
                }
            })
        }),
    )
    .debug_selector(move || selector.to_string());
    if enabled { hover_wash(row) } else { row }
}

pub fn radio_row(
    id: SharedString,
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    selected: bool,
    on_click: ClickHandler,
) -> Stateful<Div> {
    row(id, label, detail, selected, Some(on_click), None)
}

pub fn explained_radio_row(
    id: SharedString,
    label: &'static str,
    detail: Option<SharedString>,
    about: &'static About,
    selected: bool,
    on_click: ClickHandler,
) -> Stateful<Div> {
    row(id, label, detail, selected, Some(on_click), Some((label, about)))
}

pub fn disabled_radio_row(
    id: SharedString,
    label: impl Into<SharedString>,
    reason: SharedString,
) -> Stateful<Div> {
    row(id, label, Some(reason), false, None, None)
}
