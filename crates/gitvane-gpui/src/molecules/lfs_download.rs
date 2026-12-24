use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, ElementId, SharedString, div, px};

use crate::atoms::{ButtonKind, button, muted_text, press};
use crate::copy;
use crate::theme;

#[derive(Clone)]
pub enum LfsDownloadState {
    Unavailable,
    TooLarge { bytes: u64 },
    Idle { label: SharedString, on_click: Rc<dyn Fn(&mut App)> },
    Downloading,
}

pub fn lfs_download_row(id: impl Into<ElementId>, state: LfsDownloadState) -> Div {
    match state {
        LfsDownloadState::Unavailable => {
            div().child(muted_text(copy::LFS_DOWNLOAD_REMOTE_WORKSPACE))
        }
        LfsDownloadState::TooLarge { bytes } => {
            div().child(muted_text(copy::lfs_download_too_large_label(bytes)))
        }
        LfsDownloadState::Idle { label, on_click } => div().child(
            button(ButtonKind::Secondary, id, label, press(move |_, _, cx| on_click(cx)))
                .w(px(theme::LFS_DOWNLOAD_BUTTON_W_PX)),
        ),
        LfsDownloadState::Downloading => div().child(
            button(ButtonKind::Secondary, id, copy::LFS_DOWNLOADING, None)
                .w(px(theme::LFS_DOWNLOAD_BUTTON_W_PX)),
        ),
    }
}
