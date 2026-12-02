use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Bounds, ClickEvent, Div, FocusHandle, Pixels, Window, div};

use crate::atoms::{BadgeTone, IconName, IconSize, badge, icon_sized, press, pressable};
use crate::copy;
use crate::element_ids::{
    FOOTER_MESSAGES_ID, FOOTER_MESSAGES_SELECTOR, FOOTER_WARNING_ICON_SELECTOR,
    footer_badge_selector,
};
use crate::messages::MessageSeverity;
use crate::molecules::popover_host;
use crate::theme;

impl From<MessageSeverity> for BadgeTone {
    fn from(severity: MessageSeverity) -> Self {
        match severity {
            MessageSeverity::Error => Self::Danger,
            MessageSeverity::Warning => Self::Warning,
            MessageSeverity::Info => Self::Info,
        }
    }
}

pub struct MessagesTrigger {
    pub unread: [(MessageSeverity, usize); 3],
    pub focus: FocusHandle,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub panel: Option<AnyElement>,
}

pub fn messages_trigger(
    props: MessagesTrigger,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let bounds = props.bounds;
    let trigger =
        pressable(div().flex().items_center().gap_1(), FOOTER_MESSAGES_ID, press(on_toggle))
            .debug_selector(|| FOOTER_MESSAGES_SELECTOR.to_owned())
            .track_focus(&props.focus)
            .child(div().debug_selector(|| FOOTER_WARNING_ICON_SELECTOR.to_owned()).child(
                icon_sized(IconName::TriangleAlert, IconSize::Tiny, theme::palette().text_muted),
            ))
            .child(copy::MESSAGES_TITLE)
            .children(props.unread.into_iter().filter(|(_, count)| *count > 0).map(
                |(severity, count)| {
                    div()
                        .debug_selector(move || footer_badge_selector(severity))
                        .child(badge(count.to_string(), BadgeTone::from(severity)))
                },
            ));
    popover_host(trigger, props.panel, bounds, theme::MESSAGE_POPOVER_WIDTH_PX)
}
