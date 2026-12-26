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
    pub(super) fn refuse_foreign_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let checked = path.clone();
        let checking = cx
            .background_executor()
            .spawn(async move { git_engine::discover_repository_root(&checked, false) });
        cx.spawn(async move |shell, cx| {
            let Err(Error::RepositoryForeignOwner { path: refused, owner, trust }) = checking.await
            else {
                return;
            };
            let asked = shell.update(cx, |shell, cx| {
                if let Some(index) = shell.tabs.index_of_path(&path) {
                    shell.close_tab_confirmed(index, cx);
                }
                shell.ask_trust(&path, refused, owner, trust, cx);
            });
            if let Err(error) = asked {
                tracing::debug!(%error, "window closed before the folder check ended");
            }
        })
        .detach();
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
