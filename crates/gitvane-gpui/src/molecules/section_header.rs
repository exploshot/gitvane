use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, FontWeight, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{
    IconButtonKind, IconName, IconSize, count_badge, icon_button, icon_sized, pressable,
};
use crate::element_ids::{section_action_selector, section_selector};
use crate::theme;

pub struct SectionAction {
    pub icon: IconName,
    pub label: &'static str,
    pub on_click: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
}

pub fn section_header(
    prefix: &'static str,
    index: usize,
    title: &str,
    count: impl Into<SharedString>,
    expanded: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    action: Option<SectionAction>,
) -> Stateful<Div> {
    let chevron = if expanded { IconName::ChevronDown } else { IconName::ChevronRight };
    let frame = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::SECTION_HEADER_GAP_PX))
        .h(px(theme::SECTION_HEADER_HEIGHT_PX))
        .pl(px(theme::SECTION_HEADER_PADDING_LEFT_PX))
        .pr(px(theme::SECTION_HEADER_PADDING_RIGHT_PX))
        .child(icon_sized(chevron, IconSize::Branch, theme::palette().text_muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(theme::SECTION_HEADER_TEXT_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::palette().text_muted))
                .child(SharedString::from(title.to_uppercase())),
        )
        .child(count_badge(count))
        .children(action.map(|action| {
            icon_button(
                section_action_selector(prefix, index),
                action.icon,
                action.label,
                IconButtonKind::Compact { enabled: true },
                move |event, window, cx| {
                    cx.stop_propagation();
                    (action.on_click)(event, window, cx)
                },
            )
        }));
    pressable(frame, (prefix, index), true, on_toggle)
        .debug_selector(move || section_selector(prefix, index))
}
