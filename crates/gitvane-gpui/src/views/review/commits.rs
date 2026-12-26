use super::*;
use crate::model::MarkPlan;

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

    pub(super) fn shown_diff(&self) -> &DiffModel {
        match self.commits.shown() {
            Some(commit) => &commit.diff,
            None => self.model.diff(),
        }
    }

    pub(super) fn shown_diff_mut(&mut self) -> &mut DiffModel {
        match self.commits.shown_mut() {
            Some(commit) => &mut commit.diff,
            None => self.model.diff_mut(),
        }
    }

    pub(super) fn show_all_changes(&mut self, cx: &mut Context<Self>) {
        if self.commits.shown().is_some() {
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        }
        self.commits.show_all();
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

    pub(super) fn show_commit(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            self.messages.update(cx, |messages, cx| {
                let line = copy::REVIEW_COMMIT_UNLINKED;
                messages.push_severity(MessageSeverity::Info, line, None, None, cx)
            });
            return;
        };
        let base = self.model.request().and_then(|request| request.base_oid.clone());
        let (Some(base), Some(head), Some(request)) =
            (base, self.current_head(), self.commits.ask(index))
        else {
            return;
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
                match outcome.and_then(|files| view.commits.show(request, files)) {
                    Ok(true) => {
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
        let Some(commit) = self.commits.shown_mut() else {
            return;
        };
        let (parent, sha) = (commit.request.parent.clone(), commit.request.sha.clone());
        let Some((generation, file)) = commit.select(index) else {
            return;
        };
        let (file, previous) = (file.path.clone(), file.previous_path.clone());
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        let loading =
            self.runtime.review_file_diff(path.clone(), parent, sha.clone(), file, previous);
        self.spawn_tracked(copy::JOB_LOADING_REVIEW_DIFF, loading, cx, move |view, outcome, cx| {
            let Some(commit) = view.commits.shown_mut().filter(|shown| shown.request.sha == sha)
            else {
                return;
            };
            let read = outcome.and_then(|file| {
                file.ok_or_else(|| Error::Validation {
                    reason: copy::REVIEW_LOCAL_DIFF_MISSING.to_owned(),
                })
            });
            match commit.diff.apply(generation, read.map(|file| vec![file])) {
                DiffEffect::Applied => {
                    view.load_images(path.clone(), generation, (), cx);
                    view.load_uassets(path.clone(), generation, (), cx);
                    view.load_sources(path, cx);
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
