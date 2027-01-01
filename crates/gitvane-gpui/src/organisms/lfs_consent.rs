use crate::organisms::modal;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use engine_git::LfsPermission;
use gitvane_core::lfs_checkout::LfsQuestion;
use gitvane_core::lore_server::LoreHostQuestion;
use gpui::prelude::*;
use gpui::{AnyElement, App, FocusHandle, SharedString, Window, div};
use shared_errors::Error;
use shared_types::LfsDownloadRequest;
use shared_types::text_safety::sanitize;

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, button, dialog_actions, focus_ring, muted_text, press,
    tab_reachable,
};
use crate::{copy, element_ids, theme};

const MAX_NAMED_FILES: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutQuestion {
    pub repository: PathBuf,
    pub question: LfsQuestion,
}

struct ConsentText {
    title: ::texts::Text,
    body: String,
    once: ::texts::Text,
    cancel: ::texts::Text,
    accept: ::texts::Text,
    files: Vec<SharedString>,
}

impl ConsentText {
    fn asking(
        permission: &LfsPermission,
        repository: &Path,
        files: Option<Vec<SharedString>>,
    ) -> Self {
        let address = sanitize(permission.origin());
        let repository = sanitize(&repository.to_string_lossy());
        let is_storage =
            matches!(permission, LfsPermission::Storage(_) | LfsPermission::ServerInside(_));
        match (permission, files) {
            (LfsPermission::Workspace { is_inside, .. }, files) => Self {
                title: copy::LFS_WORKSPACE_CONSENT_TITLE,
                body: copy::lfs_workspace_consent_body(&address, *is_inside, &repository),
                cancel: copy::LFS_CONSENT_CANCEL,
                once: copy::LFS_WORKSPACE_CONSENT_REMEMBERED,
                accept: copy::LFS_WORKSPACE_CONSENT_ACCEPT,
                files: files.into_iter().flatten().collect(),
            },
            (LfsPermission::WorkspaceOnce { remembered, is_inside, .. }, files) => Self {
                title: copy::LFS_WORKSPACE_CHANGED_TITLE,
                body: copy::lfs_workspace_changed_body(
                    &address,
                    &sanitize(remembered),
                    *is_inside,
                    &repository,
                ),
                cancel: copy::LFS_CONSENT_CANCEL,
                once: copy::LFS_WORKSPACE_CHANGED_ONCE,
                accept: copy::LFS_CONSENT_ACCEPT,
                files: files.into_iter().flatten().collect(),
            },
            (_, None) => Self {
                title: copy::LFS_CONSENT_TITLE,
                body: copy::lfs_consent_body(&address, is_storage),
                cancel: copy::LFS_CONSENT_CANCEL,
                once: copy::LFS_CONSENT_ONCE,
                accept: copy::LFS_CONSENT_ACCEPT,
                files: Vec::new(),
            },
            (_, Some(files)) => Self {
                title: copy::LFS_CHECKOUT_CONSENT_TITLE,
                body: copy::lfs_checkout_consent_body(&address, is_storage, &repository),
                cancel: copy::LFS_CONSENT_CANCEL,
                once: copy::LFS_CHECKOUT_CONSENT_ONCE,
                accept: copy::LFS_CONSENT_ACCEPT,
                files,
            },
        }
    }
}

pub struct LfsConsent<Answer = LfsDownloadRequest> {
    text: ConsentText,
    answer: Answer,
    on_decide: ActionHandler<Option<Answer>>,
    focus: FocusHandle,
    cancel_focus: FocusHandle,
    focus_pending: bool,
    previous: Option<FocusHandle>,
}

impl LfsConsent {
    pub fn show_or_explain(
        current: &mut Option<Self>,
        error: &Error,
        asked: (&Path, &LfsDownloadRequest),
        on_decide: ActionHandler<Option<LfsDownloadRequest>>,
        cx: &mut App,
    ) -> Option<String> {
        let Some(consent) = Self::new(error, asked, on_decide, cx) else {
            return Some(error.to_string());
        };
        if current.is_some() {
            return Some(copy::LFS_CONSENT_BUSY.to_owned());
        }
        *current = Some(consent);
        None
    }

    pub fn new(
        error: &Error,
        (repository, request): (&Path, &LfsDownloadRequest),
        on_decide: ActionHandler<Option<LfsDownloadRequest>>,
        cx: &mut App,
    ) -> Option<Self> {
        let mut retry = request.clone();
        let permission = LfsPermission::asked_by(error)?;
        let host = Some(permission.origin().to_owned());
        match &permission {
            LfsPermission::Server(_) => retry.allow_server = host,
            LfsPermission::Storage(_) => retry.allow_storage = host,
            LfsPermission::ServerInside(_) => {
                retry.allow_storage.clone_from(&host);
                retry.allow_server = host;
            }
            LfsPermission::Workspace { is_inside, .. }
            | LfsPermission::WorkspaceOnce { is_inside, .. } => {
                retry.allow_storage = host.clone().filter(|_| *is_inside);
                retry.allow_server = host;
                retry.instead_of = match &permission {
                    LfsPermission::WorkspaceOnce { remembered, .. } => Some(remembered.clone()),
                    _ => None,
                };
            }
        }
        let text = ConsentText::asking(&permission, repository, None);
        Some(Self::with_text(text, retry, on_decide, cx))
    }
}

impl LfsConsent<CheckoutQuestion> {
    pub fn repository(&self) -> &Path {
        &self.answer.repository
    }

    pub fn for_checkout(
        asked: CheckoutQuestion,
        on_decide: ActionHandler<Option<CheckoutQuestion>>,
        cx: &mut App,
    ) -> Self {
        let LfsQuestion { permission, files } = &asked.question;
        let mut named: Vec<SharedString> = files
            .iter()
            .take(MAX_NAMED_FILES)
            .map(|file| sanitize(&file.path.to_string_lossy()).into())
            .collect();
        if files.len() > MAX_NAMED_FILES {
            named.push(copy::common_and_more(files.len() - MAX_NAMED_FILES).into());
        }
        let text = ConsentText::asking(permission, &asked.repository, Some(named));
        Self::with_text(text, asked, on_decide, cx)
    }
}

impl<Answer: Clone + 'static> LfsConsent<Answer> {
    pub fn for_push(
        permission: &LfsPermission,
        answer: Answer,
        on_decide: ActionHandler<Option<Answer>>,
        cx: &mut App,
    ) -> Self {
        let address = sanitize(permission.origin());
        let is_storage =
            matches!(permission, LfsPermission::Storage(_) | LfsPermission::ServerInside(_));
        let text = ConsentText {
            title: copy::LFS_PUSH_CONSENT_TITLE,
            body: copy::lfs_push_consent_body(&address, is_storage),
            once: copy::LFS_PUSH_CONSENT_ONCE,
            cancel: copy::LFS_PUSH_CONSENT_CANCEL,
            accept: copy::LFS_PUSH_CONSENT_ACCEPT,
            files: Vec::new(),
        };
        Self::with_text(text, answer, on_decide, cx)
    }

    pub fn for_lore_server(
        asked: &LoreHostQuestion,
        answer: Answer,
        on_decide: ActionHandler<Option<Answer>>,
        cx: &mut App,
    ) -> Self {
        let host = sanitize(&asked.host);
        let text = ConsentText {
            title: copy::LORE_SERVER_TITLE,
            body: match &asked.named_by {
                Some(server) => copy::lore_server_named_body(sanitize(server), host),
                None => copy::lore_server_body(host),
            },
            once: copy::LORE_SERVER_ONCE,
            cancel: copy::LORE_SERVER_CANCEL,
            accept: copy::LORE_SERVER_ACCEPT,
            files: Vec::new(),
        };
        Self::with_text(text, answer, on_decide, cx)
    }

    fn with_text(
        text: ConsentText,
        answer: Answer,
        on_decide: ActionHandler<Option<Answer>>,
        cx: &mut App,
    ) -> Self {
        Self {
            text,
            answer,
            on_decide,
            focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle().tab_stop(true),
            focus_pending: true,
            previous: None,
        }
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
        let answer = self.answer.clone();
        let files = self.text.files.iter().cloned();
        modal(element_ids::LFS_CONSENT_SELECTOR, &self.focus)
            .size(theme::LFS_CONSENT_WIDTH_PX, theme::LFS_CONSENT_HEIGHT_PX)
            .title(self.text.title)
            .body(
                div().flex().flex_col().flex_1().min_h_0().min_w_0().child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex_1()
                        .min_h_0()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            muted_text(SharedString::from(self.text.body.clone()))
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .flex_shrink_0(),
                        )
                        .child(muted_text(self.text.once).flex_shrink_0())
                        .children(files.map(|file| {
                            div().w_full().min_w_0().whitespace_normal().flex_shrink_0().child(file)
                        }))
                        .scroll_y(element_ids::LFS_CONSENT_BODY_ID),
                ),
            )
            .footer(
                dialog_actions(
                    focus_ring(
                        button(
                            ButtonKind::Secondary,
                            element_ids::LFS_CONSENT_CANCEL_ID,
                            self.text.cancel,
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
                        self.text.accept,
                        press(move |_, window, cx| {
                            if let Some(focus) = &accept_focus {
                                window.focus(focus, cx);
                            }
                            accept(Some(answer.clone()), cx);
                        }),
                    ))
                    .flex_shrink_0(),
                )
                .p_3()
                .flex_shrink_0(),
            )
            .on_escape(move |_, window, cx| {
                if let Some(focus) = &escape_focus {
                    window.focus(focus, cx);
                }
                escape(None, cx);
            })
            .show()
    }
}
