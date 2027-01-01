use crate::molecules::content_layout as layout;
use crate::symbols;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, SharedString, Window, div, px, rgb,
};

use crate::atoms::{IconName, IconSize, TooltipExt, icon_sized, press, pressable};
use crate::theme;
use gpui_base::v_flex;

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
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(theme::SPACE_4_PX))
        .whitespace_normal()
        .child(
            layout::inline(px(theme::SPACE_6_PX))
                .child(icon_sized(props.icon, IconSize::Tiny, props.severity_color))
                .child(
                    layout::flexible()
                        .font_weight(props.headline_weight)
                        .line_clamp(theme::MESSAGE_HEADLINE_MAX_LINES)
                        .text_ellipsis()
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
        .child(SharedString::from(format!("{count}{}", symbols::REPEAT_SUFFIX)))
}

pub fn message_text(text: SharedString) -> Div {
    div().w_full().min_w_0().child(text)
}

pub fn message_detail(text: SharedString) -> Div {
    message_text(text)
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .text_color(rgb(theme::palette().text_secondary))
}

pub fn message_dismiss(
    id: impl Into<ElementId>,
    selector: String,
    tooltip: impl Into<SharedString>,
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
            .size(px(theme::sized(theme::CONTROL_H_SM_PX)))
            .rounded(px(theme::RADIUS_SM_PX)),
        id,
        press(on_dismiss),
    )
    .hover(|hover| hover.bg(rgb(palette.wash_hover)))
    .hint(tooltip)
    .child(icon_sized(IconName::X, IconSize::Tiny, palette.text_muted))
    .into_any_element()
}
