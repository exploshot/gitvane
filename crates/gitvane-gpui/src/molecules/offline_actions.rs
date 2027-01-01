use gpui::prelude::*;
use gpui::{Div, SharedString};

use crate::atoms::{ClickHandler, IconButtonKind, IconName, icon_button};
use crate::copy;

pub fn offline_actions(
    take_id: impl Into<SharedString>,
    release_id: impl Into<SharedString>,
    take: Option<ClickHandler>,
    release: Option<ClickHandler>,
) -> Div {
    gpui_base::h_flex()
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
            copy::COMMON_RELEASE_OFFLINE_COPIES,
            IconButtonKind::Compact,
            release,
        ))
}
