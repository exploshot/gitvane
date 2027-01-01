use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, FontWeight, SharedString, Stateful, Window, deferred, px, rgb,
};

use crate::atoms::{
    IconName, IconSize, ScrollRegion, icon_sized, press, pressable, secondary_button,
};
use crate::copy;
use crate::element_ids::{
    COPY_NOTICE_SELECTOR, MESSAGE_TOAST_SELECTOR, TOAST_DETAILS_TEXT_ID, TOAST_MORE_ID,
    toast_card_id, toast_details_id, toast_details_selector, toast_dismiss_id,
    toast_dismiss_selector,
};
use crate::molecules::{
    MessageCardProps, message_card, message_detail, message_dismiss, message_text, repeat_badge,
};
use crate::theme;
use gpui_base::v_flex;

crate::model::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ToastKind {
        Error => (theme::palette().danger, IconName::CircleX),
        Warning => (theme::palette().warning, IconName::TriangleAlert),
        Success => (theme::palette().success, IconName::CircleCheck),
    }
    border: u32 = 0;
    icon: IconName = 1;
}

pub struct ToastCardProps {
    pub id: u64,
    pub kind: ToastKind,
    pub summary: SharedString,
    pub details: Option<SharedString>,
    pub note: Option<SharedString>,
    pub details_open: bool,
    pub detail_in_body: bool,
    pub details_max_height_px: f32,
    pub count: usize,
    pub actions: Vec<Stateful<Div>>,
}

fn technical_details(
    props: &ToastCardProps,
    text: SharedString,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let color = theme::palette().text_secondary;
    let id = props.id;
    let chevron = if props.details_open { IconName::ChevronDown } else { IconName::ChevronRight };
    v_flex()
        .text_color(rgb(color))
        .child(
            pressable(
                layout::inline(px(theme::SPACE_4_PX))
                    .child(icon_sized(chevron, IconSize::Tiny, color))
                    .child(copy::TOAST_DETAILS),
                toast_details_id(props.id),
                press(on_toggle),
            )
            .debug_selector(move || toast_details_selector(id)),
        )
        .children(props.details_open.then(|| {
            message_detail(text)
                .debug_selector(|| TOAST_DETAILS_TEXT_ID.to_owned())
                .mt(px(theme::SPACE_8_PX))
                .max_h(px(props.details_max_height_px))
                .scroll_y_fit((TOAST_DETAILS_TEXT_ID, props.id as usize))
        }))
        .into_any_element()
}

pub fn toast_card(
    props: ToastCardProps,
    on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_toggle_details: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let note = props.note.clone().map(|note| message_text(note).into_any_element());
    let details = props.details.clone().map(|text| {
        if props.detail_in_body {
            message_text(text)
                .debug_selector(|| TOAST_DETAILS_TEXT_ID.to_owned())
                .max_h(px(props.details_max_height_px))
                .scroll_y_fit((TOAST_DETAILS_TEXT_ID, props.id as usize))
                .into_any_element()
        } else {
            technical_details(&props, text, on_toggle_details)
        }
    });
    let body = note.into_iter().chain(details).collect();
    let mut actions: Vec<AnyElement> = props
        .actions
        .into_iter()
        .map(|action| action.flex_none().underline().into_any_element())
        .collect();
    let answers_below = props.detail_in_body && actions.len() > 1;
    let footer = answers_below.then(|| {
        layout::inline(px(theme::SPACE_12_PX))
            .justify_end()
            .children(std::mem::take(&mut actions))
            .into_any_element()
    });
    let header_extra = (props.count > 1)
        .then(|| repeat_badge(props.count).into_any_element())
        .into_iter()
        .chain(actions)
        .collect();
    let card = message_card(MessageCardProps {
        severity_color: props.kind.border(),
        icon: props.kind.icon(),
        headline: props.summary,
        headline_weight: FontWeight::NORMAL,
        header_extra,
        dismiss: message_dismiss(
            toast_dismiss_id(props.id),
            toast_dismiss_selector(props.id),
            copy::TOAST_DISMISS.as_str(),
            on_dismiss,
        ),
        body,
        footer,
    })
    .id(toast_card_id(props.id))
    .debug_selector(|| MESSAGE_TOAST_SELECTOR.to_owned())
    .flex_none();
    toast_surface(card, props.kind)
}

fn toast_surface<E: Styled>(surface: E, kind: ToastKind) -> E {
    let palette = theme::palette();
    surface
        .p(px(theme::SPACE_12_PX))
        .rounded(px(theme::RADIUS_MD_PX))
        .border_1()
        .border_color(rgb(kind.border()))
        .bg(rgb(palette.panel_background))
        .shadow(theme::shadow_lg())
        .text_size(px(theme::sized(theme::TYPE_ROW_PRIMARY_PX)))
        .text_color(rgb(palette.text))
}

pub fn copy_notice(line: impl Into<SharedString>) -> AnyElement {
    let kind = ToastKind::Success;
    let notice = toast_surface(layout::inline(px(theme::SPACE_8_PX)), kind)
        .debug_selector(|| COPY_NOTICE_SELECTOR.to_owned())
        .child(icon_sized(kind.icon(), IconSize::Tiny, kind.border()))
        .child(line.into());
    let row =
        layout::inline(px(theme::SPACE_8_PX)).justify_end().mb(px(theme::SPACE_8_PX)).child(notice);
    deferred(row).with_priority(theme::COPY_NOTICE_PRIORITY).into_any_element()
}

pub fn toast_overflow(
    hidden: usize,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    secondary_button(TOAST_MORE_ID, copy::common_more(hidden), on_click)
        .debug_selector(|| TOAST_MORE_ID.to_owned())
        .flex()
        .flex_none()
        .justify_end()
        .w_full()
        .text_color(rgb(theme::palette().accent))
        .shadow(theme::shadow_lg())
}
