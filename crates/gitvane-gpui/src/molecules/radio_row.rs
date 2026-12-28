use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{ClickHandler, hover_wash, meta_text, pressable, selected_wash};
use crate::copy::About;
use crate::molecules::{RowHeading, settings_row_frame};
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

fn row(
    id: SharedString,
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    selected: bool,
    on_click: Option<ClickHandler>,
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
                .child(div().type_primary().child(label.into()))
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
    row(id, label, detail, selected, Some(on_click))
}

pub fn explained_radio_row(
    id: SharedString,
    label: &'static str,
    about: &'static About,
    detail: Option<AnyElement>,
    selected: bool,
    on_click: ClickHandler,
) -> Stateful<Div> {
    let frame = settings_row_frame(
        id.to_string(),
        RowHeading::new(label, about),
        detail,
        [radio(selected).into_any_element()],
    );
    let handler: ClickHandler = Box::new(move |event, window, cx| {
        if !selected {
            on_click(event, window, cx);
        }
    });
    hover_wash(pressable(frame, id, Some(handler)))
}

pub fn disabled_radio_row(
    id: SharedString,
    label: impl Into<SharedString>,
    reason: SharedString,
) -> Stateful<Div> {
    row(id, label, Some(reason), false, None)
}
