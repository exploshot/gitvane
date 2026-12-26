use std::path::{Path, PathBuf};

use gpui::prelude::*;
use gpui::{AnyElement, ClickEvent, Context, KeyDownEvent, Window};
use shared_errors::Error;

use super::AppShell;
use crate::copy;
use crate::model::{ConsequenceView, ManagementConfirmation};
use crate::molecules::{DialogFocus, FocusTrap};
use crate::organisms::{confirmation_card, scrim_modal};
use crate::runtime::is_remote_path;

type FollowUp = Box<dyn FnOnce(&mut AppShell, &mut Context<AppShell>)>;

struct Question {
    then: Option<FollowUp>,
    requested: PathBuf,
    refused: PathBuf,
    folder: PathBuf,
    owner: String,
}

pub(super) struct FolderTrust {
    question: Option<Question>,
    focus: DialogFocus,
    requests: u64,
}

impl FolderTrust {
    pub(super) fn new(cx: &mut Context<AppShell>) -> Self {
        Self { question: None, focus: DialogFocus::new(cx), requests: 0 }
    }
}

impl AppShell {
    pub(super) fn open_checked_repository(
        &mut self,
        path: PathBuf,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        if is_remote_path(&path) {
            self.open_repository(path, cx);
            return then(self, cx);
        }
        self.trust.requests += 1;
        let request = self.trust.requests;
        let listed = self.tabs.index_of_path(&path).is_some();
        let checked = path.clone();
        let checking = cx
            .background_executor()
            .spawn(async move { git_engine::discover_repository_root(&checked, false) });
        cx.spawn(async move |shell, cx| {
            let found = checking.await;
            let applied = shell.update(cx, |shell, cx| {
                if listed && shell.tabs.index_of_path(&path).is_none() {
                    return;
                }
                match found {
                    Err(Error::RepositoryForeignOwner { path: refused, owner, trust }) => {
                        let then: FollowUp = Box::new(then);
                        shell.ask_trust(&path, refused, owner, trust, Some(then), cx)
                    }
                    Ok(_) | Err(_) => {
                        let superseded = request != shell.trust.requests;
                        let newer = superseded.then(|| shell.active_tab_key()).flatten();
                        shell.open_repository(path, cx);
                        then(shell, cx);
                        shell.reactivate(newer, cx);
                    }
                }
            });
            if let Err(error) = applied {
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
        then: Option<FollowUp>,
        cx: &mut Context<Self>,
    ) {
        self.trust.question = trust.as_ref().map(|folder| Question {
            then,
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
            Ok(()) => match question.then {
                Some(then) => self.open_checked_repository(question.requested, cx, then),
                None => self
                    .dashboard
                    .update(cx, |dashboard, cx| dashboard.open_path(question.requested, cx)),
            },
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
