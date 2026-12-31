use super::*;
use crate::atoms::reveal_row;
use crate::messages::{push_note, push_severity};
use crate::model::{CommitOpening, CommitRefusal, MarkPlan};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::views) enum DiffSlot {
    Request,
    Commit,
}

pub(super) struct ReviewPlace {
    mode: ReviewMode,
    diff: Point<Pixels>,
    tree: Point<Pixels>,
}

impl ReviewPlace {
    pub(super) fn forget_diff_offset(&mut self) {
        self.diff = point(px(0.0), px(0.0));
    }
}

pub(super) struct Listing<'a> {
    pub(super) rows: &'a [ReviewRow],
    pub(super) file_count: usize,
    pub(super) selected: Option<usize>,
}

impl ReviewView {
    pub(super) fn listing(&self) -> Listing<'_> {
        match self.commits.shown() {
            Some(commit) => Listing {
                rows: commit.rows(),
                file_count: commit.file_count(),
                selected: commit.selected(),
            },
            None => Listing {
                rows: self.model.rows(),
                file_count: self.model.file_count(),
                selected: self.model.selected(),
            },
        }
    }

    pub(super) fn shown_slot(&self) -> DiffSlot {
        match self.commits.shown() {
            Some(_) => DiffSlot::Commit,
            None => DiffSlot::Request,
        }
    }

    pub(super) fn slot_diff(&self, slot: DiffSlot) -> &DiffModel {
        match slot {
            DiffSlot::Request => &self.model.diff,
            DiffSlot::Commit => &self.commits.diff,
        }
    }

    pub(super) fn slot_diff_mut(&mut self, slot: DiffSlot) -> &mut DiffModel {
        match slot {
            DiffSlot::Request => &mut self.model.diff,
            DiffSlot::Commit => &mut self.commits.diff,
        }
    }

    pub(super) fn shown_diff(&self) -> &DiffModel {
        self.slot_diff(self.shown_slot())
    }

    pub(super) fn shown_diff_mut(&mut self) -> &mut DiffModel {
        self.slot_diff_mut(self.shown_slot())
    }

    pub(super) fn leave_commit(&mut self) -> Option<ReviewMode> {
        let shown = self.commits.shown().is_some();
        self.commits.show_all();
        let place = self.before_commit.take().filter(|_| shown)?;
        self.scroll.set_offset(place.diff);
        self.tree_scroll.set_offset(place.tree);
        Some(place.mode)
    }

    pub(super) fn show_all_changes(&mut self, cx: &mut Context<Self>) {
        if let Some(mode) = self.leave_commit() {
            self.set_mode(mode, cx);
        }
        cx.notify();
    }

    pub(super) fn load_commits(&mut self, cx: &mut Context<Self>) {
        if self.model.side_tab != ReviewSideTab::Commits {
            return;
        }
        let (Some(key), Some(head)) = (self.snapshot_key.clone(), self.current_head()) else {
            return;
        };
        let generation = self.model.generation();
        let loading = self.runtime.review_snapshot_commits(key, head.clone());
        self.spawn_model_tracked(None, generation, loading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(listed) => {
                    if view.commits.settle(&head, listed) {
                        view.explain_closed_commit(copy::REVIEW_COMMIT_GONE.as_str(), cx);
                        view.show_all_changes(cx);
                    }
                    view.load_commit_marks(head, cx);
                }
                Err(error) => view.report(copy::REVIEW_COMMITS_FAILED.as_str(), &error, cx),
            }
            cx.notify();
        });
    }

    fn load_commit_marks(&mut self, head: String, cx: &mut Context<Self>) {
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            return;
        };
        let enabled = theme::palette().mark_agent_commits;
        let MarkPlan::Load(load) = self.commits.marks.plan(enabled, Some(&head)) else {
            return;
        };
        let loading = self.runtime.agent_commit_marks(path, load.known_clock);
        self.spawn_tracked(None, loading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(loaded) => view.commits.marks.apply(&load.snapshot, loaded),
                Err(error) => view.report(copy::AGENT_MARKS_LOAD_FAILED.as_str(), &error, cx),
            }
            cx.notify();
        });
    }

    fn explain_closed_commit(&self, line: &'static str, cx: &mut Context<Self>) {
        push_severity(&self.messages, MessageSeverity::Info, line, None, None, cx);
    }

    pub(super) fn open_commit(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.refuse_commit_switch(cx) {
            return;
        }
        let checkout = self.linked.as_ref().map(|linked| linked.path.clone());
        let base = self.model.request().and_then(|request| request.base_oid.clone());
        let range = base.zip(self.current_head());
        let CommitOpening { request, checkout: path, base, head } =
            match self.commits.ask(index, checkout, range) {
                Ok(opening) => opening,
                Err(refusal) => {
                    return self.explain_closed_commit(refusal_line(refusal).as_str(), cx);
                }
            };
        reveal_row(&self.commit_scroll, index, theme::sized(theme::REVIEW_COMMIT_ROW_HEIGHT_PX));
        self.keep_draft_composer(cx);
        let from = self.mode;
        self.set_mode(ReviewMode::Files, cx);
        let review = self.model.target().workspace_review();
        let preparing = self.runtime.review_comparison(review, base, head);
        let runtime = self.runtime.clone();
        let (parent, sha) = (request.parent.clone(), request.sha.clone());
        let loading = async move {
            preparing.await?;
            runtime.review_files(path, parent, sha).await
        };
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_FILES.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                let place = view.commits.shown().is_none().then(|| ReviewPlace {
                    mode: from,
                    diff: view.scroll.offset(),
                    tree: view.tree_scroll.offset(),
                });
                let asked = request.clone();
                match outcome.and_then(|files| view.commits.show(request, files)) {
                    Ok(true) => {
                        view.before_commit = place.or_else(|| view.before_commit.take());
                        view.pending_jump = None;
                        let layout = view.model.diff.layout();
                        view.shown_diff_mut().set_layout(layout);
                        view.select_commit_file(0, cx);
                    }
                    Ok(false) => {}
                    Err(error) => {
                        view.commits.abandon(&asked);
                        view.report(copy::REVIEW_FILES_FAILED.as_str(), &error, cx);
                    }
                }
                if view.commits.idle() && view.mode == ReviewMode::Files {
                    view.set_mode(from, cx);
                }
                cx.notify();
            },
        );
    }

    pub(super) fn refuse_commit_switch(&mut self, cx: &mut Context<Self>) -> bool {
        self.draft_saving() && self.refuse_open_edit(copy::REVIEW_COMMIT_OPEN_FAILED.as_str(), cx)
    }

    pub(super) fn step_commit(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.model.side_tab != ReviewSideTab::Commits {
            self.model.side_tab = ReviewSideTab::Commits;
            self.load_commits(cx);
        }
        if let Some(index) = self.commits.neighbour(delta) {
            self.open_commit(index, cx);
        }
        cx.notify();
    }

    pub(super) fn move_commit_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(index) = self.commits.move_cursor(delta) {
            let row = theme::sized(theme::REVIEW_COMMIT_ROW_HEIGHT_PX);
            reveal_row(&self.commit_scroll, index, row);
            cx.notify();
        }
    }

    pub(super) fn select_commit_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            return;
        };
        let Some(commit) = self.commits.shown() else {
            return;
        };
        let (parent, sha) = (commit.request.parent.clone(), commit.request.sha.clone());
        let Some((generation, file)) = self.commits.select(index) else {
            return;
        };
        let (file, previous) = (file.path.clone(), file.previous_path.clone());
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        let loading =
            self.runtime.review_file_diff(path.clone(), parent, sha.clone(), file, previous);
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_DIFF.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                if view.commits.shown().is_none_or(|shown| shown.request.sha != sha) {
                    return;
                }
                let read = outcome.and_then(|file| {
                    file.ok_or_else(|| Error::Validation {
                        reason: copy::REVIEW_LOCAL_DIFF_MISSING.to_owned(),
                    })
                });
                match view.commits.diff.apply(generation, read.map(|file| vec![file])) {
                    DiffEffect::Applied => {
                        view.load_images(path.clone(), generation, DiffSlot::Commit, cx);
                        view.load_uassets(path.clone(), generation, DiffSlot::Commit, cx);
                        view.load_sounds(path.clone(), generation, DiffSlot::Commit, cx);
                        view.load_sources(path, DiffSlot::Commit, cx);
                    }
                    DiffEffect::Failed(detail) => {
                        push_note(&view.messages, copy::REVIEW_DIFF_FAILED, Some(detail), cx)
                    }
                    _ => {}
                }
                cx.notify();
            },
        );
        cx.notify();
    }
}

fn refusal_line(refusal: CommitRefusal) -> ::texts::Text {
    match refusal {
        CommitRefusal::Unlinked => copy::REVIEW_COMMIT_UNLINKED,
        CommitRefusal::NoBase => copy::REVIEW_COMMIT_NO_BASE,
        CommitRefusal::NoParent => copy::REVIEW_COMMIT_NO_PARENT,
    }
}
