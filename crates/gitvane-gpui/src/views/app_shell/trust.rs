use std::path::{Path, PathBuf};

use gpui::prelude::*;
use gpui::{AnyElement, ClickEvent, Context, KeyDownEvent, Window};
use shared_errors::Error;

use super::AppShell;
use crate::copy;
use crate::model::{ConsequenceView, ManagementConfirmation};
use crate::molecules::{DialogFocus, FocusTrap};
use crate::organisms::{confirmation_card, scrim_modal};

pub(super) struct FolderTrust {
    question: Option<(PathBuf, String)>,
    focus: DialogFocus,
}

impl FolderTrust {
    pub(super) fn new(cx: &mut Context<AppShell>) -> Self {
        Self { question: None, focus: DialogFocus::new(cx) }
    }
}

impl AppShell {
    pub(super) fn refuse_foreign_folder(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let Err(error) = git_engine::discover_repository_root(path, false) else {
            return false;
        };
        let Error::RepositoryForeignOwner { path: folder, owner } = &error else {
            return false;
        };
        self.trust.question = Some((folder.clone(), owner.clone()));
        self.report(copy::OPEN_FAILED, error, cx);
        cx.notify();
        true
    }

    fn trust_folder(&mut self, cx: &mut Context<Self>) {
        let Some((folder, _)) = self.trust.question.take() else {
            return;
        };
        match git_engine::trust_folder(&folder) {
            Ok(()) => self.open_repository(folder, cx),
            Err(error) => self.report(copy::TRUST_FOLDER_FAILED, error, cx),
        }
        cx.notify();
    }

    fn dismiss_trust_question(&mut self, cx: &mut Context<Self>) {
        self.trust.question = None;
        cx.notify();
    }

    pub(super) fn trust_question(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.trust.focus.follow_inside(self.trust.question.is_some(), window, cx);
        let (folder, owner) = self.trust.question.as_ref()?;
        let text = ManagementConfirmation::trust_folder(copy::trust_folder_subject(folder, owner));
        let card = confirmation_card(
            &text,
            &ConsequenceView::none(),
            Box::new(cx.listener(|shell, _: &ClickEvent, _, cx| shell.trust_folder(cx))),
            Box::new(cx.listener(|shell, _: &ClickEvent, _, cx| shell.dismiss_trust_question(cx))),
        );
        let card = card.trap_focus(&self.trust.focus.trap).on_escape(
            cx.listener(|shell, _: &KeyDownEvent, _, cx| shell.dismiss_trust_question(cx)),
        );
        Some(scrim_modal(card).into_any_element())
    }
}
