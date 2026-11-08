use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Div, FocusHandle, Pixels, Window, anchored,
    canvas, deferred, div, point, px,
};

use crate::atoms::{BadgeTone, IconName, badge, icon, pressable};
use crate::copy;
use crate::element_ids::{
    FOOTER_MESSAGES_ID, FOOTER_MESSAGES_SELECTOR, FOOTER_WARNING_ICON_SELECTOR,
    footer_badge_selector,
};
use crate::messages::MessageSeverity;
use crate::theme;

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
        pressable(div().flex().items_center().gap_1(), FOOTER_MESSAGES_ID, true, on_toggle)
            .debug_selector(|| FOOTER_MESSAGES_SELECTOR.to_owned())
            .track_focus(&props.focus)
            .child(
                div()
                    .debug_selector(|| FOOTER_WARNING_ICON_SELECTOR.to_owned())
                    .child(icon(IconName::TriangleAlert, theme::TEXT_MUTED)),
            )
            .child(copy::MESSAGES_TRIGGER)
            .children(props.unread.into_iter().filter(|(_, count)| *count > 0).map(
                |(severity, count)| {
                    div()
                        .debug_selector(move || footer_badge_selector(severity))
                        .child(badge(count.to_string(), BadgeTone::from(severity)))
                },
            ));
    let popover = props.panel.map(|panel| {
        deferred(
            anchored()
                .anchor(Anchor::BottomLeft)
                .offset(point(px(0.), px(-theme::MESSAGE_POPOVER_GAP_PX)))
                .snap_to_window()
                .child(div().w(px(theme::MESSAGE_POPOVER_WIDTH_PX)).child(panel)),
        )
        .with_priority(1)
    });
    div()
        .relative()
        .flex_none()
        .child(canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().size_full())
        .child(trigger)
        .children(popover)
}
