use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{ClickHandler, IconButtonKind, IconName, icon_button};
use crate::copy;

pub fn offline_actions(
    take_id: impl Into<SharedString>,
    release_id: impl Into<SharedString>,
    take: Option<ClickHandler>,
    release: Option<ClickHandler>,
) -> Div {
    div()
        .flex()
        .items_center()
        .child(icon_button(
            take_id,
            IconName::Pin,
            copy::OFFLINE_TAKE_ACTION,
            IconButtonKind::Compact,
            take,
        ))
        .child(icon_button(
            release_id,
            IconName::Trash,
            copy::OFFLINE_RELEASE_ACTION,
            IconButtonKind::Compact,
            release,
        ))
}
