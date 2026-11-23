use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, FontWeight, SharedString, Stateful, Window, div, px, rgb,
};

use crate::atoms::{ButtonKind, IconName, IconSize, button, icon_sized, pressable};
use crate::copy;
use crate::element_ids::{
    MESSAGE_TOAST_SELECTOR, TOAST_DETAILS_TEXT_ID, TOAST_MORE_ID, toast_card_id, toast_details_id,
    toast_details_selector, toast_dismiss_id, toast_dismiss_selector,
};
use crate::molecules::{MessageCardProps, message_card, message_detail, message_dismiss};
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

    pub fn icon(self) -> IconName {
        match self {
            Self::Error => IconName::CircleX,
            Self::Warning => IconName::TriangleAlert,
            Self::Success => IconName::CircleCheck,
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
    pub count: usize,
    pub action: Option<Stateful<Div>>,
}

fn technical_details(
    props: &ToastCardProps,
    text: SharedString,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let color = theme::palette().text_secondary;
    let id = props.id;
    div()
        .flex()
        .flex_col()
        .text_color(rgb(color))
        .child(
            pressable(
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::TOAST_DETAILS_TOGGLE_GAP_PX))
                    .child(icon_sized(IconName::ChevronRight, IconSize::Tiny, color))
                    .child(copy::TOAST_DETAILS),
                toast_details_id(props.id),
                true,
                on_toggle,
            )
            .debug_selector(move || toast_details_selector(id)),
        )
        .children(props.details_open.then(|| {
            message_detail(text)
                .id((TOAST_DETAILS_TEXT_ID, props.id as usize))
                .debug_selector(|| TOAST_DETAILS_TEXT_ID.to_owned())
                .mt(px(theme::TOAST_GAP_PX))
                .max_h(px(props.details_max_height_px))
                .overflow_y_scroll()
        }))
        .into_any_element()
}

pub fn toast_card(
    props: ToastCardProps,
    on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_toggle_details: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let body = props
        .details
        .clone()
        .map(|text| technical_details(&props, text, on_toggle_details))
        .into_iter()
        .collect();
    let count = (props.count > 1).then(|| {
        div()
            .font_family(theme::MONO_FONT_FAMILY)
            .text_color(rgb(palette.text_muted))
            .child(SharedString::from(format!("{}{}", props.count, copy::REPEAT_SUFFIX)))
            .into_any_element()
    });
    let header_extra = count
        .into_iter()
        .chain(props.action.map(|action| action.flex_none().underline().into_any_element()))
        .collect();
    message_card(MessageCardProps {
        severity_color: props.kind.border(),
        icon: props.kind.icon(),
        headline: props.summary,
        headline_weight: FontWeight::NORMAL,
        header_extra,
        dismiss: message_dismiss(
            toast_dismiss_id(props.id),
            toast_dismiss_selector(props.id),
            copy::TOAST_DISMISS,
            on_dismiss,
        ),
        body,
        footer: None,
    })
    .id(toast_card_id(props.id))
    .debug_selector(|| MESSAGE_TOAST_SELECTOR.to_owned())
    .flex_none()
    .p(px(theme::TOAST_PADDING_PX))
    .rounded(px(theme::TOAST_RADIUS_PX))
    .border_1()
    .border_color(rgb(props.kind.border()))
    .bg(rgb(palette.panel_background))
    .shadow(vec![theme::elevation_shadow()])
    .text_size(px(theme::TOAST_TEXT_PX))
    .text_color(rgb(palette.text))
}

pub fn toast_overflow(
    hidden: usize,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(ButtonKind::Secondary, TOAST_MORE_ID, copy::toast_more(hidden), true, on_click)
        .debug_selector(|| TOAST_MORE_ID.to_owned())
        .flex()
        .flex_none()
        .justify_end()
        .w_full()
        .text_color(rgb(theme::palette().accent))
        .shadow(vec![theme::elevation_shadow()])
}
