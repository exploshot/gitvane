use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, px};

use crate::atoms::{
    ClickHandler, IconButtonKind, IconName, SurfaceVariant, icon_button, muted_text, opaque_surface,
};
use crate::copy;
use crate::element_ids::{FIND_BAR_SELECTOR, FIND_CLOSE_ID, FIND_NEXT_ID, FIND_PREVIOUS_ID};
use crate::theme;

pub struct FindBarHandlers {
    pub previous: ClickHandler,
    pub next: ClickHandler,
    pub close: ClickHandler,
}

pub fn find_bar(
    input: Stateful<Div>,
    counter: Option<SharedString>,
    handlers: FindBarHandlers,
) -> Div {
    let stepping = counter.is_some();
    opaque_surface(SurfaceVariant::Island)
        .debug_selector(|| FIND_BAR_SELECTOR.to_owned())
        .absolute()
        .top(px(theme::FIND_BAR_OFFSET_PX))
        .right(px(theme::FIND_BAR_OFFSET_PX))
        .flex()
        .items_center()
        .gap_1()
        .p_1()
        .child(input)
        .children(counter.map(muted_text))
        .child(icon_button(
            FIND_PREVIOUS_ID,
            IconName::ChevronUp,
            copy::FIND_PREVIOUS,
            IconButtonKind::Compact { enabled: stepping },
            handlers.previous,
        ))
        .child(icon_button(
            FIND_NEXT_ID,
            IconName::ChevronDown,
            copy::FIND_NEXT,
            IconButtonKind::Compact { enabled: stepping },
            handlers.next,
        ))
        .child(icon_button(
            FIND_CLOSE_ID,
            IconName::X,
            copy::FIND_CLOSE,
            IconButtonKind::Compact { enabled: true },
            handlers.close,
        ))
}
