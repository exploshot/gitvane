use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, SharedString, Window, div, px, rgb,
};

use crate::atoms::{IconName, IconSize, TooltipExt, icon_sized, pressable};
use crate::copy;
use crate::theme;

pub struct MessageCardProps {
    pub severity_color: u32,
    pub icon: IconName,
    pub headline: SharedString,
    pub headline_weight: FontWeight,
    pub header_extra: Vec<AnyElement>,
    pub dismiss: AnyElement,
    pub body: Vec<AnyElement>,
    pub footer: Option<AnyElement>,
}

pub fn message_card(props: MessageCardProps) -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(px(theme::MESSAGE_ROW_GAP_PX))
        .whitespace_normal()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(theme::MESSAGE_ROW_HEAD_GAP_PX))
                .child(icon_sized(props.icon, IconSize::Tiny, props.severity_color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(props.headline_weight)
                        .line_clamp(theme::MESSAGE_HEADLINE_MAX_LINES)
                        .child(props.headline),
                )
                .children(props.header_extra)
                .child(props.dismiss),
        )
        .children(props.body)
        .children(props.footer)
}

pub fn repeat_badge(count: usize) -> Div {
    div()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_color(rgb(theme::palette().text_muted))
        .child(SharedString::from(format!("{count}{}", copy::REPEAT_SUFFIX)))
}

pub fn message_text(text: SharedString) -> Div {
    div().w_full().min_w_0().child(text)
}

pub fn message_detail(text: SharedString) -> Div {
    message_text(text)
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::MESSAGE_META_TEXT_PX))
        .text_color(rgb(theme::palette().text_secondary))
}

pub fn message_dismiss(
    id: impl Into<ElementId>,
    selector: String,
    tooltip: &'static str,
    on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let palette = theme::palette();
    pressable(
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(theme::MESSAGE_DISMISS_PX))
            .rounded(px(theme::MESSAGE_DISMISS_RADIUS_PX)),
        id,
        true,
        on_dismiss,
    )
    .hover(|hover| hover.bg(rgb(palette.wash_hover)))
    .hint(tooltip)
    .child(icon_sized(IconName::X, IconSize::Tiny, palette.text_muted))
    .into_any_element()
}
