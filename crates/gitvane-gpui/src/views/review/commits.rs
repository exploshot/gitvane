use super::*;
use crate::model::MarkPlan;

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
            DiffSlot::Request => self.model.diff(),
            DiffSlot::Commit => &self.commits.diff,
        }
    }

    pub(super) fn slot_diff_mut(&mut self, slot: DiffSlot) -> &mut DiffModel {
        match slot {
            DiffSlot::Request => self.model.diff_mut(),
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
        if self.model.side_tab() != ReviewSideTab::Commits {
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
                    view.commits.settle(&head, listed);
                    view.load_commit_marks(head, cx);
                }
                Err(error) => view.report(copy::REVIEW_COMMITS_FAILED, &error, cx),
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
                Err(error) => view.report(copy::AGENT_MARKS_LOAD_FAILED, &error, cx),
            }
            cx.notify();
        });
    }

    fn explain_closed_commit(&self, line: &'static str, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(MessageSeverity::Info, line, None, None, cx)
        });
    }

    pub(super) fn show_commit(&mut self, index: usize, from: ReviewMode, cx: &mut Context<Self>) {
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            return self.explain_closed_commit(copy::REVIEW_COMMIT_UNLINKED, cx);
        };
        let base = self.model.request().and_then(|request| request.base_oid.clone());
        let (Some(base), Some(head)) = (base, self.current_head()) else {
            return self.explain_closed_commit(copy::REVIEW_COMMIT_NO_BASE, cx);
        };
        let Some(request) = self.commits.ask(index) else {
            return self.explain_closed_commit(copy::REVIEW_COMMIT_NO_PARENT, cx);
        };
        let generation = self.model.generation();
        let review = self.model.target().workspace_review();
        let preparing = self.runtime.review_comparison(review, base, head);
        let runtime = self.runtime.clone();
        let (parent, sha) = (request.parent.clone(), request.sha.clone());
        let loading = async move {
            preparing.await?;
            runtime.review_files(path, parent, sha).await
        };
        self.spawn_model_tracked(
            copy::JOB_LOADING_REVIEW_FILES,
            generation,
            loading,
            cx,
            move |view, outcome, cx| {
                let place = view.commits.shown().is_none().then(|| ReviewPlace {
                    mode: from,
                    diff: view.scroll.offset(),
                    tree: view.tree_scroll.offset(),
                });
                match outcome.and_then(|files| view.commits.show(request, files)) {
                    Ok(true) => {
                        view.before_commit = place.or_else(|| view.before_commit.take());
                        view.pending_jump = None;
                        let layout = view.model.diff().layout();
                        view.shown_diff_mut().set_layout(layout);
                        view.select_commit_file(0, cx);
                    }
                    Ok(false) => {}
                    Err(error) => view.report(copy::REVIEW_FILES_FAILED, &error, cx),
                }
                cx.notify();
            },
        );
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
        self.spawn_tracked(copy::JOB_LOADING_REVIEW_DIFF, loading, cx, move |view, outcome, cx| {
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
                    view.load_sources(path, DiffSlot::Commit, cx);
                }
                DiffEffect::Failed(detail) => view.messages.update(cx, |messages, cx| {
                    messages.push(copy::REVIEW_DIFF_FAILED, Some(detail), cx)
                }),
                _ => {}
            }
            cx.notify();
        });
        cx.notify();
    }
}
