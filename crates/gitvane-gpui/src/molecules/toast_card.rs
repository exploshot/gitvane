use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, IconSize, action_button, icon, icon_sized, pressable, text_tooltip};
use crate::copy;
use crate::element_ids::{
    MESSAGE_TOAST_SELECTOR, TOAST_DETAILS_TEXT_ID, TOAST_DETAILS_TEXT_SELECTOR, TOAST_MORE_ID,
    TOAST_MORE_SELECTOR, toast_card_id, toast_details_id, toast_details_selector, toast_dismiss_id,
    toast_dismiss_selector,
};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Error,
    Warning,
    Success,
}

impl ToastKind {
    pub fn border(self) -> u32 {
        let palette = theme::palette();
        match self {
            Self::Error => palette.danger,
            Self::Warning => palette.warning,
            Self::Success => palette.success,
        }
    }
}

pub struct ToastCardProps {
    pub id: u64,
    pub kind: ToastKind,
    pub summary: SharedString,
    pub details: Option<SharedString>,
    pub details_open: bool,
    pub details_max_height_px: f32,
    pub action: Option<Stateful<Div>>,
}

fn technical_details(
    props: &ToastCardProps,
    text: SharedString,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let color = theme::palette().text_secondary;
    let id = props.id;
    let chevron = if props.details_open { IconName::ChevronDown } else { IconName::ChevronRight };
    div()
        .mt(px(theme::TOAST_GAP_PX))
        .flex()
        .flex_col()
        .text_color(rgb(color))
        .child(
            pressable(
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::TOAST_DETAILS_TOGGLE_GAP_PX))
                    .child(icon_sized(chevron, IconSize::Tiny, color))
                    .child(copy::TOAST_DETAILS),
                toast_details_id(props.id),
                true,
                on_toggle,
            )
            .debug_selector(move || toast_details_selector(id)),
        )
        .children(props.details_open.then(|| {
            div()
                .id((TOAST_DETAILS_TEXT_ID, props.id as usize))
                .debug_selector(|| TOAST_DETAILS_TEXT_SELECTOR.to_owned())
                .mt(px(theme::TOAST_GAP_PX))
                .max_h(px(props.details_max_height_px))
                .overflow_y_scroll()
                .font_family(theme::MONO_FONT_FAMILY)
                .text_size(px(theme::TOAST_DETAILS_TEXT_PX))
                .child(text)
        }))
}

fn dismiss_button(
    id: u64,
    on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    pressable(
        div()
            .size(px(theme::TOAST_DISMISS_SIZE_PX))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(theme::TOAST_RADIUS_PX))
            .child(icon(IconName::X, palette.text_secondary)),
        toast_dismiss_id(id),
        true,
        on_dismiss,
    )
    .debug_selector(move || toast_dismiss_selector(id))
    .tooltip(text_tooltip(copy::TOAST_DISMISS))
    .hover(|hover| hover.bg(rgb(palette.surface_raised)))
}

pub fn toast_card(
    props: ToastCardProps,
    on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_toggle_details: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let details =
        props.details.clone().map(|text| technical_details(&props, text, on_toggle_details));
    div()
        .id(toast_card_id(props.id))
        .debug_selector(|| MESSAGE_TOAST_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .items_start()
        .gap(px(theme::TOAST_GAP_PX))
        .w_full()
        .p(px(theme::TOAST_PADDING_PX))
        .rounded(px(theme::TOAST_RADIUS_PX))
        .border_1()
        .border_color(rgb(props.kind.border()))
        .bg(rgb(palette.panel_background))
        .shadow_lg()
        .text_size(px(theme::TOAST_TEXT_PX))
        .text_color(rgb(palette.text))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().child(props.summary))
                .children(details),
        )
        .children(props.action.map(|action| action.flex_none().underline()))
        .child(dismiss_button(props.id, on_dismiss))
}

pub fn toast_overflow(
    hidden: usize,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    action_button(TOAST_MORE_ID, copy::toast_more(hidden), true, on_click)
        .debug_selector(|| TOAST_MORE_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .justify_end()
        .w_full()
        .text_color(rgb(theme::palette().accent))
        .shadow_lg()
}
