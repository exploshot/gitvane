use gpui::prelude::*;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, ClickEvent, Div, ElementId, SharedString, Stateful,
    Transformation, Window, div, percentage, px, rgb,
};

use crate::atoms::{IconName, IconSize, control_chrome, icon_sized, pressable, text_tooltip};
use crate::theme;

const SPINNER_ANIMATION: &str = "spinner";

fn framed_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let (border, background) = if primary {
        (palette.accent, palette.accent_bg.rgba())
    } else {
        (palette.border, rgb(palette.surface_raised))
    };
    let frame = div().px_3().py_1().rounded_md().border_1().text_sm();
    pressable(
        frame
            .border_color(rgb(border))
            .bg(background)
            .when(primary, |button| {
                button.font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(palette.accent))
            })
            .child(label.into()),
        id,
        enabled,
        on_click,
    )
}

fn selectable(
    id: impl Into<ElementId>,
    build: impl FnOnce(ElementId) -> Stateful<Div>,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let selector = id.clone();
    build(id).debug_selector(move || selector.to_string())
}

pub fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    selectable(id, |id| framed_button(id, label, false, enabled, on_click))
}

pub fn danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let danger = rgb(theme::palette().danger);
    selectable(id, |id| {
        pressable(
            div()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .text_sm()
                .border_color(danger)
                .text_color(danger)
                .child(label.into()),
            id,
            enabled,
            on_click,
        )
    })
}

pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    framed_button(id, label, true, enabled, on_click)
}

pub fn compact_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    pressable(
        div()
            .flex()
            .items_center()
            .min_h(px(theme::COMPACT_BUTTON_MIN_HEIGHT_PX))
            .px(px(theme::COMPACT_BUTTON_PADDING_X_PX))
            .py(px(theme::COMPACT_BUTTON_PADDING_Y_PX))
            .rounded(px(theme::COMPACT_BUTTON_RADIUS_PX))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface_raised))
            .text_size(px(theme::COMPACT_BUTTON_TEXT_PX))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(rgb(palette.text_secondary))
            .child(label.into()),
        id,
        enabled,
        on_click,
    )
}

pub fn text_action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    selectable(id, |id| {
        pressable(
            div().text_sm().text_color(rgb(theme::palette().accent)).child(label.into()),
            id,
            enabled,
            on_click,
        )
    })
}

pub fn back_action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    chevron_action(id, label, (IconName::ChevronLeft, IconSize::Tiny, true), enabled, on_click)
}

pub fn chevron_action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    (glyph, size, leading): (IconName, IconSize, bool),
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let accent = theme::palette().accent;
    let chevron = icon_sized(glyph, size, accent);
    let body = div().flex().items_center().gap_1().text_sm().text_color(rgb(accent));
    let body = if leading {
        body.child(chevron).child(label.into())
    } else {
        body.child(label.into()).child(chevron)
    };
    pressable(body, id, enabled, on_click)
}

pub fn control_button(
    id: impl Into<ElementId>,
    glyph: IconName,
    label: Option<SharedString>,
    tooltip: SharedString,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    control_chrome(
        pressable(
            div()
                .flex()
                .items_center()
                .gap(px(theme::CONTROL_BUTTON_GAP_PX))
                .px(px(theme::CONTROL_BUTTON_PADDING_X_PX))
                .py(px(theme::CONTROL_BUTTON_PADDING_Y_PX))
                .rounded(px(theme::CONTROL_BUTTON_RADIUS_PX))
                .text_size(px(theme::TOOLBAR_TEXT_PX))
                .child(control_glyph(&id, glyph))
                .children(label),
            id,
            enabled,
            on_click,
        ),
        enabled,
    )
    .tooltip(text_tooltip(tooltip))
}

fn control_glyph(id: &ElementId, glyph: IconName) -> AnyElement {
    let icon = icon_sized(glyph, IconSize::Tiny, theme::palette().text_secondary);
    if glyph != IconName::LoaderCircle {
        return icon.into_any_element();
    }
    icon.with_animation(
        (id.clone(), SPINNER_ANIMATION),
        Animation::new(Duration::from_millis(theme::SPINNER_PERIOD_MS)).repeat(),
        |spinner, progress| {
            spinner.with_transformation(Transformation::rotate(percentage(progress)))
        },
    )
    .into_any_element()
}
