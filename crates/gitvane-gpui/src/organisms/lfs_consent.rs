use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, FocusHandle, SharedString, Window, div, px};
use shared_errors::{Error, LfsDownloadRefusal};
use shared_types::LfsDownloadRequest;

use super::{ModalSections, ModalShell, modal_shell};
use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, button, dialog_actions, focus_ring, muted_text, press,
    section_title, tab_reachable,
};
use crate::{copy, element_ids, theme};

pub struct LfsConsent {
    host: String,
    storage: bool,
    retry: LfsDownloadRequest,
    on_decide: ActionHandler<Option<LfsDownloadRequest>>,
    focus: FocusHandle,
    cancel_focus: FocusHandle,
    focus_pending: bool,
    previous: Option<FocusHandle>,
}

impl LfsConsent {
    pub fn new(
        error: &Error,
        request: &LfsDownloadRequest,
        on_decide: ActionHandler<Option<LfsDownloadRequest>>,
        cx: &mut App,
    ) -> Option<Self> {
        let Error::LfsDownload { host: Some(host), reason } = error else {
            return None;
        };
        let mut retry = request.clone();
        let storage = match reason {
            LfsDownloadRefusal::RepositoryNamesOtherServer => {
                retry.allow_server = Some(host.clone());
                false
            }
            LfsDownloadRefusal::StorageNeedsConsent => {
                retry.allow_storage = Some(host.clone());
                true
            }
            _ => return None,
        };
        Some(Self {
            host: host.clone(),
            storage,
            retry,
            on_decide,
            focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle().tab_stop(true),
            focus_pending: true,
            previous: None,
        })
    }

    pub fn render(&mut self, window: &mut Window, cx: &mut App) -> AnyElement {
        if std::mem::take(&mut self.focus_pending) {
            self.previous = window.focused(cx);
            window.focus(&self.cancel_focus, cx);
        }
        let (cancel, accept, escape) =
            (Rc::clone(&self.on_decide), Rc::clone(&self.on_decide), Rc::clone(&self.on_decide));
        let (cancel_focus, accept_focus, escape_focus) =
            (self.previous.clone(), self.previous.clone(), self.previous.clone());
        let retry = self.retry.clone();
        modal_shell(
            &ModalShell {
                selector: element_ids::LFS_CONSENT_SELECTOR,
                width_px: theme::LFS_CONSENT_WIDTH_PX,
                height_px: theme::LFS_CONSENT_HEIGHT_PX,
                focus: &self.focus,
            },
            ModalSections {
                header: div().p_3().child(section_title(copy::LFS_CONSENT_TITLE)),
                toolbar: div(),
                body: div().flex_1().min_h_0().child(
                    div()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(muted_text(SharedString::from(copy::lfs_consent_body(
                            &self.host,
                            self.storage,
                        ))))
                        .child(muted_text(copy::LFS_CONSENT_ONCE))
                        .scroll_y_fit(element_ids::LFS_CONSENT_BODY_ID),
                ),
                footer: dialog_actions(
                    focus_ring(
                        button(
                            ButtonKind::Secondary,
                            element_ids::LFS_CONSENT_CANCEL_ID,
                            copy::LFS_CONSENT_CANCEL,
                            press(move |_, window, cx| {
                                if let Some(focus) = &cancel_focus {
                                    window.focus(focus, cx);
                                }
                                cancel(None, cx);
                            }),
                        ),
                        &self.cancel_focus,
                    )
                    .flex_shrink_0(),
                    tab_reachable(button(
                        ButtonKind::Primary,
                        element_ids::LFS_CONSENT_ACCEPT_ID,
                        SharedString::from(copy::lfs_consent_accept(&self.host)),
                        press(move |_, window, cx| {
                            if let Some(focus) = &accept_focus {
                                window.focus(focus, cx);
                            }
                            accept(Some(retry.clone()), cx);
                        }),
                    ))
                    .min_w_0()
                    .max_w(px(theme::LFS_CONSENT_ACCEPT_MAX_WIDTH_PX))
                    .truncate(),
                )
                .p_3()
                .flex_shrink_0(),
            },
            move |_, window, cx| {
                if let Some(focus) = &escape_focus {
                    window.focus(focus, cx);
                }
                escape(None, cx);
            },
        )
    }
}
