use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use std::rc::Rc;

use gpui::{
    App, ClickEvent, Div, ElementId, Pixels, Point, Role, SharedString, Stateful, Svg, Window, div,
    px, rgb,
};

use crate::atoms::{ClickHandler, TooltipExt, keyboard_row, named, press_if, pressable};
use crate::theme::{self, ThemeStyle};

pub type ContextRequest = Rc<dyn Fn(&str, Point<Pixels>, &mut App)>;

fn menu_body(label: impl IntoElement, shortcut: Option<SharedString>, destructive: bool) -> Div {
    let color = if destructive { theme::palette().danger } else { theme::palette().text };
    layout::inline(layout::LOOSE)
        .flex_shrink_0()
        .justify_between()
        .px_3()
        .py_1()
        .type_primary()
        .text_color(rgb(color))
        .child(div().min_w_0().truncate().child(label))
        .children(shortcut.map(|chord| {
            div()
                .flex_shrink_0()
                .type_secondary()
                .text_color(rgb(theme::palette().text_secondary))
                .child(chord)
        }))
}

pub fn menu_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    destructive: bool,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let selector = id.clone();
    let label = label.into();
    let enabled = on_click.is_some();
    named(
        pressable(menu_body(label.clone(), None, destructive), id, on_click),
        Role::MenuItem,
        label,
    )
    .debug_selector(move || selector.to_string())
    .when(enabled, keyboard_row)
}

pub fn icon_label(glyph: Svg, label: impl Into<SharedString>) -> Div {
    layout::inline(layout::NORMAL).child(glyph).child(label.into())
}

pub fn icon_menu_row(
    id: impl Into<ElementId>,
    glyph: Svg,
    label: impl Into<SharedString>,
    destructive: bool,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let label = label.into();
    let enabled = on_click.is_some();
    named(
        pressable(menu_body(icon_label(glyph, label.clone()), None, destructive), id, on_click),
        Role::MenuItem,
        label,
    )
    .when(enabled, keyboard_row)
}

pub fn disabled_reason(reason: impl Into<SharedString>) -> Div {
    div().type_secondary().text_color(rgb(theme::palette().text_secondary)).child(reason.into())
}

pub fn reason_menu_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    reason: Option<SharedString>,
    shortcut: Option<SharedString>,
    destructive: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let selector = id.clone();
    let enabled = reason.is_none();
    let label = label.into();
    named(
        pressable(menu_body(label.clone(), shortcut, destructive), id, press_if(enabled, on_click)),
        Role::MenuItem,
        label,
    )
    .debug_selector(move || selector.to_string())
    .when(enabled, keyboard_row)
    .when_some(reason, |row, reason| row.aria_description(reason.clone()).hint(reason))
}

pub fn menu_highlight(row: Stateful<Div>, highlighted: bool) -> Stateful<Div> {
    row.tab_stop(false).when(highlighted, |row| row.bg(theme::palette().accent_bg.rgba()))
}

pub fn menu_separator() -> Div {
    div().flex_shrink_0().my_1().h(px(theme::PANEL_BORDER_PX)).bg(rgb(theme::palette().border))
}
