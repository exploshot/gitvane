use gpui::prelude::*;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, Pixels, Point, Role, SharedString, Stateful, Svg,
    Window, div, px, rgb,
};

use crate::atoms::{TooltipExt, mono_text, named, pressable};
use crate::theme;

pub type ContextRequest = Rc<dyn Fn(&str, Point<Pixels>, &mut App)>;

fn menu_body(label: impl IntoElement, shortcut: Option<SharedString>, destructive: bool) -> Div {
    let color = if destructive { theme::palette().danger } else { theme::palette().text };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap_3()
        .px_3()
        .py_1()
        .text_sm()
        .text_color(rgb(color))
        .child(div().min_w_0().truncate().child(label))
        .children(shortcut.map(|chord| {
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(rgb(theme::palette().text_secondary))
                .child(chord)
        }))
}

pub fn menu_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    destructive: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    named(
        pressable(menu_body(label.clone(), None, destructive), id, enabled, on_click),
        Role::MenuItem,
        label,
    )
}

pub fn icon_label(glyph: Svg, label: impl Into<SharedString>) -> Div {
    div().flex().items_center().gap_2().child(glyph).child(label.into())
}

pub fn icon_menu_row(
    id: impl Into<ElementId>,
    glyph: Svg,
    label: impl Into<SharedString>,
    enabled: bool,
    destructive: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    named(
        pressable(
            menu_body(icon_label(glyph, label.clone()), None, destructive),
            id,
            enabled,
            on_click,
        ),
        Role::MenuItem,
        label,
    )
}

pub fn rich_menu_row(
    id: impl Into<ElementId>,
    leading: Option<AnyElement>,
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    trailing: Option<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    let body = div()
        .flex()
        .items_center()
        .gap_2()
        .children(leading)
        .child(mono_text(label.clone(), theme::palette().text))
        .children(detail.map(disabled_reason));
    named(pressable(menu_body(body, trailing, false), id, true, on_click), Role::MenuItem, label)
}

pub fn disabled_reason(reason: impl Into<SharedString>) -> Div {
    div().text_xs().text_color(rgb(theme::palette().text_secondary)).child(reason.into())
}

pub fn reason_menu_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    reason: Option<SharedString>,
    shortcut: Option<SharedString>,
    destructive: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let enabled = reason.is_none();
    let label = label.into();
    named(
        pressable(menu_body(label.clone(), shortcut, destructive), id, enabled, on_click),
        Role::MenuItem,
        label,
    )
    .when_some(reason, |row, reason| row.aria_description(reason.clone()).hint(reason))
}

pub fn menu_highlight(row: Stateful<Div>, highlighted: bool) -> Stateful<Div> {
    row.when(highlighted, |row| row.bg(theme::palette().accent_bg.rgba()))
}

pub fn menu_separator() -> Div {
    div().flex_shrink_0().my_1().h(px(theme::PANEL_BORDER_PX)).bg(rgb(theme::palette().border))
}
