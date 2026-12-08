use gpui::prelude::*;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, ClickEvent, Div, ElementId, Role, SharedString,
    Stateful, Transformation, Window, div, percentage, px, rgb,
};

use crate::atoms::{
    ClickHandler, IconName, IconSize, TooltipExt, control_chrome, icon_sized, named, press,
    press_if, pressable,
};
use crate::theme::{self, ThemeStyle};

const SPINNER_ANIMATION: &str = "spinner";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
    Pressed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonSize {
    Default,
    Sm,
    Row,
    Compact,
}

struct ButtonMetrics {
    height_px: f32,
    pad_x_px: f32,
    radius_px: f32,
    text_px: f32,
    weight: gpui::FontWeight,
}

impl ButtonSize {
    const fn metrics(self) -> ButtonMetrics {
        match self {
            Self::Default => ButtonMetrics {
                height_px: 34.0,
                pad_x_px: 15.0,
                radius_px: theme::RADIUS_XL_PX,
                text_px: theme::TYPE_ROW_PRIMARY_PX,
                weight: gpui::FontWeight::SEMIBOLD,
            },
            Self::Sm => ButtonMetrics {
                height_px: theme::CONTROL_H_PX,
                pad_x_px: theme::SPACE_8_PX,
                radius_px: theme::RADIUS_MD_PX,
                text_px: theme::TYPE_CAPTION_PX,
                weight: gpui::FontWeight::SEMIBOLD,
            },
            Self::Row => ButtonMetrics {
                height_px: theme::STATUS_PILL_HEIGHT_PX,
                pad_x_px: theme::CHIP_PADDING_X_PX,
                radius_px: theme::RADIUS_SM_PX,
                text_px: theme::TEXT_META_PX,
                weight: gpui::FontWeight::SEMIBOLD,
            },
            Self::Compact => ButtonMetrics {
                height_px: 30.0,
                pad_x_px: theme::SPACE_12_PX,
                radius_px: theme::RADIUS_XL_PX,
                text_px: 12.5,
                weight: gpui::FontWeight::MEDIUM,
            },
        }
    }
}

pub fn button(
    kind: ButtonKind,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    sized_button(kind, ButtonSize::Compact, id, label, on_click)
}

pub fn sized_button(
    kind: ButtonKind,
    size: ButtonSize,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let palette = theme::palette();
    let id: ElementId = id.into();
    let selector = id.clone();
    let (border, background, text) = match kind {
        ButtonKind::Primary => (rgb(palette.accent), palette.accent_bg.rgba(), palette.accent),
        ButtonKind::Secondary => (rgb(palette.border), rgb(palette.surface_raised), palette.text),
        ButtonKind::Ghost => (rgb(palette.border), gpui::Rgba::default(), palette.text),
        ButtonKind::Danger => (rgb(palette.danger), rgb(palette.surface_raised), palette.danger),
        ButtonKind::Pressed => (gpui::Rgba::default(), palette.accent_bg.rgba(), palette.accent),
    };
    let label = label.into();
    let metrics = size.metrics();
    named(
        pressable(
            div()
                .flex()
                .items_center()
                .min_h(px(metrics.height_px))
                .px(px(metrics.pad_x_px))
                .rounded(px(metrics.radius_px))
                .border_1()
                .text_size(px(metrics.text_px))
                .font_weight(metrics.weight)
                .border_color(border)
                .bg(background)
                .text_color(rgb(text))
                .child(label.clone()),
            id,
            on_click,
        ),
        Role::Button,
        label,
    )
    .debug_selector(move || selector.to_string())
}

pub fn secondary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(ButtonKind::Secondary, id, label, press(on_click))
}

pub fn refresh_button(
    id: impl Into<ElementId>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    secondary_button(id, crate::copy::REFRESH, on_click)
}

pub fn text_action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let selector = id.clone();
    let label = label.into();
    named(
        pressable(
            div().type_primary().text_color(rgb(theme::palette().accent)).child(label.clone()),
            id,
            on_click,
        ),
        Role::Button,
        label,
    )
    .debug_selector(move || selector.to_string())
}

pub fn back_action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    chevron_action(id, label, (IconName::ChevronLeft, IconSize::Tiny, true), on_click)
}

pub fn chevron_action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    (glyph, size, leading): (IconName, IconSize, bool),
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let accent = theme::palette().accent;
    let chevron = icon_sized(glyph, size, accent);
    let body = div().flex().items_center().gap_1().min_w_0().type_primary().text_color(rgb(accent));
    let label = div().min_w_0().truncate().child(label.into());
    let body =
        if leading { body.child(chevron).child(label) } else { body.child(label).child(chevron) };
    pressable(body, id, on_click)
}

pub fn control_button(
    id: impl Into<ElementId>,
    glyph: IconName,
    label: Option<SharedString>,
    tooltip: SharedString,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    control_surface(id, glyph, label, on_click).hint(tooltip)
}

pub fn control_button_bare(
    id: impl Into<ElementId>,
    glyph: IconName,
    label: Option<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    control_surface(id, glyph, label, press_if(enabled, on_click))
}

fn control_surface(
    id: impl Into<ElementId>,
    glyph: IconName,
    label: Option<SharedString>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let enabled = on_click.is_some();
    control_chrome(
        pressable(
            div()
                .flex()
                .items_center()
                .gap(px(theme::SPACE_4_PX))
                .px(px(theme::SPACE_8_PX))
                .py(px(theme::SPACE_4_PX))
                .rounded(px(theme::RADIUS_SM_PX))
                .text_size(px(theme::TYPE_ROW_PRIMARY_PX))
                .child(control_glyph(&id, glyph))
                .children(label),
            id,
            on_click,
        ),
        enabled,
    )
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
