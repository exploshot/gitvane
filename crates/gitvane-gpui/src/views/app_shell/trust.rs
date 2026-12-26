use std::path::{Path, PathBuf};

use gpui::prelude::*;
use gpui::{AnyElement, ClickEvent, Context, KeyDownEvent, Window};
use shared_errors::Error;

use super::AppShell;
use crate::copy;
use crate::model::{ConsequenceView, ManagementConfirmation};
use crate::molecules::{DialogFocus, FocusTrap};
use crate::organisms::{confirmation_card, scrim_modal};

struct Question {
    requested: PathBuf,
    refused: PathBuf,
    folder: PathBuf,
    owner: String,
}

pub(super) struct FolderTrust {
    question: Option<Question>,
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
        let Error::RepositoryForeignOwner { path: refused, owner, trust } = error else {
            return false;
        };
        self.ask_trust(path, refused, owner, trust, cx);
        true
    }

    pub(super) fn ask_trust(
        &mut self,
        requested: &Path,
        refused: PathBuf,
        owner: String,
        trust: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.trust.question = trust.as_ref().map(|folder| Question {
            requested: requested.to_path_buf(),
            refused: refused.clone(),
            folder: folder.clone(),
            owner: owner.clone(),
        });
        let error = Error::RepositoryForeignOwner { path: refused, owner, trust };
        self.report(copy::OPEN_FAILED, error, cx);
        cx.notify();
    }

    fn trust_folder(&mut self, cx: &mut Context<Self>) {
        let Some(question) = self.trust.question.take() else {
            return;
        };
        match git_engine::trust_folder(&question.folder) {
            Ok(()) => self
                .dashboard
                .update(cx, |dashboard, cx| dashboard.open_path(question.requested, cx)),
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
        let Question { folder, refused, owner, .. } = self.trust.question.as_ref()?;
        let subject = copy::trust_folder_subject(folder, refused, owner);
        let text = ManagementConfirmation::trust_folder(subject);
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
