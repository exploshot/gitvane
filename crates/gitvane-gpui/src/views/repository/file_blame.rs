use gpui::{App, ClickEvent, Context, Entity, Pixels, Point, Window, px};
use shared_errors::{Error, Result};
use shared_types::{FileHistoryEntry, MissingContents};

use super::RepositoryView;
use super::tracked::LoadKind;
use crate::atoms::ClickHandler;
use crate::copy;
use crate::messages::MessageCentre;
use crate::model::{
    Before, BlameCommit, BlameModel, CommitCard, DiffMode, InspectionEffect, InspectionRequest,
};
use crate::organisms::DetailIntent;
use crate::views::{BlameCardParts, BlameHost, drive_scoped_hover_card, report_inspection};

fn missing_history(request: &InspectionRequest) -> MissingContents {
    MissingContents::History {
        revision: request.revision.clone(),
        path: Some(request.path.clone()),
    }
}

impl RepositoryView {
    pub(super) fn toggle_history(&mut self, cx: &mut Context<Self>) {
        if self.detail.inspection().is_open() {
            self.detail_mut().inspection_mut().close();
            cx.notify();
            return;
        }
        let Some((path, revision)) = self.revision_file() else {
            return;
        };
        self.load_history(path, revision, cx);
    }

    pub(super) fn reload_file_history(&mut self, cx: &mut Context<Self>) {
        if self.detail.inspection().is_open()
            && let Some((path, revision)) = self.revision_file()
        {
            self.load_history(path, revision, cx);
        }
    }

    fn load_history(&mut self, path: String, revision: String, cx: &mut Context<Self>) {
        let request = self.detail_mut().inspection_mut().begin(path, revision);
        self.inspection_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        let generation = request.generation;
        let contents = missing_history(&request);
        let loading = self.runtime.file_history(self.path.clone(), request);
        self.spawn_single_flight(
            LoadKind::Inspection,
            copy::JOB_LOADING_FILE_HISTORY,
            loading,
            cx,
            move |view, outcome, cx| view.apply_inspection(generation, contents, outcome, cx),
        );
        cx.notify();
    }

    fn apply_inspection(
        &mut self,
        generation: u64,
        contents: MissingContents,
        outcome: Result<Vec<FileHistoryEntry>>,
        cx: &mut Context<Self>,
    ) {
        let missing = matches!(outcome, Err(Error::ContentNotCloned));
        let effect = self.detail_mut().inspection_mut().apply(generation, outcome);
        if missing && effect != InspectionEffect::Stale {
            self.report_missing_files(copy::INSPECTION_FAILED, contents, cx);
            cx.notify();
        } else {
            report_inspection(&self.messages, effect, cx);
        }
    }

    pub(super) fn toggle_blame(&mut self, cx: &mut Context<Self>) {
        if !self.detail.blame().enabled() {
            self.detail_mut().inspection_mut().close();
        }
        let target = self.blame_target();
        self.flip_blame(target, cx);
    }

    pub(super) fn sync_blame(&mut self, cx: &mut Context<Self>) {
        let target = self.blame_target();
        self.reload_blame(target, cx);
    }

    pub(super) fn retry_blame(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.detail.blame().target().cloned() {
            self.begin_blame(target, cx);
        }
    }

    fn blame_target(&self) -> Option<Before> {
        self.revision_file().map(|(path, revision)| Before { revision, path })
    }

    fn blame_before(&mut self, before: Before, cx: &mut Context<Self>) {
        let was_file = self.diff.mode() == DiffMode::File;
        self.diff.set_mode(DiffMode::File);
        if let Some((path, revision)) = self.revision_file().filter(|_| !was_file) {
            self.load_file_view(path, revision, cx);
        }
        self.begin_blame(before, cx);
    }
}

impl BlameHost for RepositoryView {
    fn blame_model(&self) -> &BlameModel {
        self.detail.blame()
    }

    fn blame_model_mut(&mut self) -> &mut BlameModel {
        self.detail_mut().blame_mut()
    }

    fn blame_card(&self) -> &CommitCard {
        &self.blame_card
    }

    fn blame_card_mut(&mut self) -> &mut CommitCard {
        &mut self.blame_card
    }

    fn blame_messages(&self) -> &Entity<MessageCentre> {
        &self.messages
    }

    fn hover_blame_card(
        &mut self,
        sha: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        drive_scoped_hover_card(
            self,
            |view: &mut Self| view.blame_card_mut(),
            sha,
            (entered, pointer),
            None,
            Self::redraw_diff,
            cx,
        );
    }

    fn start_blame(&mut self, request: InspectionRequest, cx: &mut Context<Self>) {
        self.inspection_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        let generation = request.generation;
        let contents = missing_history(&request);
        let loading = self.runtime.file_blame(self.path.clone(), request);
        self.spawn_single_flight(
            LoadKind::Blame,
            copy::JOB_LOADING_BLAME,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Err(Error::ContentNotCloned) => {
                    let failed = Err(Error::ContentNotCloned);
                    let effect = view.blame_model_mut().apply(generation, failed, 0);
                    if effect != InspectionEffect::Stale {
                        view.report_missing_files(copy::INSPECTION_FAILED, contents, cx);
                    }
                    cx.notify();
                }
                outcome => view.apply_blame(generation, outcome, cx),
            },
        );
    }

    fn blame_card_parts(&self, commit: &BlameCommit, cx: &mut Context<Self>) -> BlameCardParts<'_> {
        let entity = cx.entity();
        let sha = commit.sha.clone();
        let on_show: ClickHandler = {
            let entity = entity.clone();
            Box::new(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                entity.update(cx, |this, cx| {
                    this.dismiss_blame_card();
                    this.detail_intent(DetailIntent::Navigate(sha.clone()), cx)
                })
            })
        };
        let on_before = commit.before.clone().map(|before| -> ClickHandler {
            let entity = entity.clone();
            Box::new(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                entity.update(cx, |this, cx| this.blame_before(before.clone(), cx))
            })
        });
        BlameCardParts {
            picture: self.graph.picture_of(&commit.email),
            binding: self.settings.issue_binding(),
            actions: self.card_actions(&entity),
            on_show: Some(on_show),
            on_before,
        }
    }
}
