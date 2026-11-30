use std::rc::Rc;
use std::time::SystemTime;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Context, Deferred, Pixels, Point, Window, px};
use shared_errors::Result;
use shared_types::{FileBlame, FileHistoryEntry};

use super::RepositoryView;
use super::tracked::LoadKind;
use crate::atoms::{ClickHandler, HoverHandler};
use crate::copy;
use crate::model::times::epoch_seconds;
use crate::model::{Before, DiffMode, InspectionEffect};
use crate::molecules::{
    BlameHovercard, HashAction, IssueHover, IssueOpen, blame_hovercard, hovercard_host,
};
use crate::organisms::DetailIntent;
use crate::theme;

impl RepositoryView {
    pub(super) fn toggle_history(&mut self, cx: &mut Context<Self>) {
        if self.detail.inspection().is_open() {
            self.detail.inspection_mut().close();
            cx.notify();
            return;
        }
        let Some((path, revision)) = self.revision_file() else {
            return;
        };
        let request = self.detail.inspection_mut().begin(path, revision);
        self.inspection_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        let generation = request.generation;
        let loading = self.runtime.file_history(self.path.clone(), request);
        self.spawn_single_flight(
            LoadKind::Inspection,
            copy::JOB_LOADING_FILE_HISTORY,
            loading,
            cx,
            move |view, outcome, cx| view.apply_inspection(generation, outcome, cx),
        );
        cx.notify();
    }

    fn apply_inspection(
        &mut self,
        generation: u64,
        outcome: Result<Vec<FileHistoryEntry>>,
        cx: &mut Context<Self>,
    ) {
        let effect = self.detail.inspection_mut().apply(generation, outcome);
        self.report_inspection(effect, cx);
    }

    fn report_inspection(&mut self, effect: InspectionEffect, cx: &mut Context<Self>) {
        if let InspectionEffect::Failed(detail) = effect {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::INSPECTION_FAILED, Some(detail), cx)
            });
        }
        cx.notify();
    }

    pub(super) fn toggle_blame(&mut self, cx: &mut Context<Self>) {
        if self.detail.blame().enabled() {
            self.detail.blame_mut().disable();
            self.dismiss_blame_card();
            cx.notify();
            return;
        }
        let Some((path, revision)) = self.revision_file() else {
            return;
        };
        self.detail.inspection_mut().close();
        self.load_blame(Before { revision, path }, cx);
    }

    pub(super) fn reload_blame(&mut self, cx: &mut Context<Self>) {
        if !self.detail.blame().enabled() {
            return;
        }
        match self.revision_file() {
            Some((path, revision)) if self.detail.blame().targets(&path, &revision) => {}
            Some((path, revision)) => self.load_blame(Before { revision, path }, cx),
            None => {
                self.detail.blame_mut().disable();
                self.dismiss_blame_card();
            }
        }
    }

    fn load_blame(&mut self, target: Before, cx: &mut Context<Self>) {
        self.dismiss_blame_card();
        let request = self.detail.blame_mut().begin(target);
        self.inspection_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        let generation = request.generation;
        let loading = self.runtime.file_blame(self.path.clone(), request);
        self.spawn_single_flight(
            LoadKind::Blame,
            copy::JOB_LOADING_BLAME,
            loading,
            cx,
            move |view, outcome, cx| view.apply_blame(generation, outcome, cx),
        );
        cx.notify();
    }

    fn apply_blame(&mut self, generation: u64, outcome: Result<FileBlame>, cx: &mut Context<Self>) {
        let now = epoch_seconds(SystemTime::now());
        let effect = self.detail.blame_mut().apply(generation, outcome, now);
        self.report_inspection(effect, cx);
    }

    fn blame_before(&mut self, before: Before, cx: &mut Context<Self>) {
        self.dismiss_blame_card();
        self.diff.set_mode(DiffMode::File);
        self.load_blame(before, cx);
    }

    pub(super) fn hover_blame_card(
        &mut self,
        sha: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.hover_card(|view| &mut view.blame_card, sha, entered, pointer, None, cx);
    }

    pub(super) fn dismiss_blame_card(&mut self) {
        self.blame_card.dismiss();
    }

    pub(super) fn blame_card_host(&self, cx: &mut Context<Self>) -> Option<Deferred> {
        let sha = self.blame_card.open()?.to_owned();
        let commit = self.detail.blame().commit(&sha)?;
        let entity = cx.entity();
        let on_hover: HoverHandler = {
            let entity = entity.clone();
            let sha = sha.clone();
            Box::new(move |hovered, window, cx| {
                let pointer = window.mouse_position();
                entity.update(cx, |this, cx| this.hover_blame_card(&sha, *hovered, pointer, cx))
            })
        };
        let on_copy: HashAction = {
            let entity = entity.clone();
            Rc::new(move |text: &str, cx: &mut App| {
                entity.update(cx, |this, cx| this.copy_card_text(text, cx))
            })
        };
        let on_issue: IssueOpen = {
            let entity = entity.clone();
            Rc::new(move |key: &str, pointer: Point<Pixels>, cx: &mut App| {
                entity.update(cx, |this, cx| this.open_issue_card(key, pointer, cx))
            })
        };
        let on_issue_hover: IssueHover = {
            let entity = entity.clone();
            Rc::new(move |key: &str, entered: bool, pointer: Point<Pixels>, cx: &mut App| {
                entity.update(cx, |this, cx| this.hover_pill_card(key, entered, pointer, cx))
            })
        };
        let on_show: ClickHandler = {
            let entity = entity.clone();
            Box::new(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                entity.update(cx, |this, cx| {
                    this.dismiss_blame_card();
                    this.detail_intent(DetailIntent::Navigate(sha.clone()), cx)
                })
            })
        };
        let on_before: Option<ClickHandler> = commit.before.clone().map(|before| {
            let entity = entity.clone();
            let handler: ClickHandler =
                Box::new(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    entity.update(cx, |this, cx| this.blame_before(before.clone(), cx))
                });
            handler
        });
        let panel = blame_hovercard(BlameHovercard {
            commit,
            issue_binding: self.settings.issue_binding(),
            on_copy: &on_copy,
            on_issue: &on_issue,
            on_issue_hover: &on_issue_hover,
            on_show,
            on_before,
        })
        .into_any_element();
        Some(hovercard_host(
            panel,
            theme::COMMIT_CARD_WIDTH_PX,
            self.blame_card.anchor(),
            on_hover,
            None,
        ))
    }
}
