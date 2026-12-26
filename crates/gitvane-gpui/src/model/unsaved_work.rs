use crate::copy;
use crate::model::{PullRequestBarState, ReviewDrafts, ReviewForm, ThreadCompose};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct UnsavedWork {
    saveable: bool,
    lost: Vec<&'static str>,
}

impl UnsavedWork {
    pub fn of_bar(bar: &PullRequestBarState) -> Self {
        Self { saveable: false, lost: bar.unsent_text() }
    }

    pub fn of_quit(composing: bool, mut lost: Vec<&'static str>) -> Self {
        if composing {
            lost.insert(0, copy::REVIEW_UNSENT_COMMIT_MESSAGE);
        }
        lost.dedup();
        Self { saveable: false, lost }
    }

    pub fn of_review(
        drafts: &ReviewDrafts,
        head_known: bool,
        thread: Option<&ThreadCompose>,
        form: &ReviewForm,
        bar: &PullRequestBarState,
    ) -> Self {
        let mut work = Self::of_bar(bar);
        if let Some(thread) = thread.filter(|thread| thread.unsaved()) {
            work.lost.push(thread.title());
        }
        if !form.body().trim().is_empty() {
            work.lost.push(copy::REVIEW_UNSENT_SUMMARY);
        }
        if drafts.unsaved_text() {
            if drafts.unkeepable_text() || !head_known {
                work.lost.push(copy::REVIEW_UNSENT_COMMENT);
            } else {
                work.saveable = true;
            }
        }
        if drafts.held_text() {
            work.hold([copy::REVIEW_UNSENT_COMMENT]);
        }
        work
    }

    pub fn hold(&mut self, names: impl IntoIterator<Item = &'static str>) {
        for name in names {
            if !self.lost.contains(&name) {
                self.lost.push(name);
            }
        }
    }

    pub fn into_lost(self) -> Vec<&'static str> {
        self.lost
    }

    pub fn is_empty(&self) -> bool {
        !self.saveable && self.lost.is_empty()
    }

    pub fn saveable(&self) -> bool {
        self.saveable
    }

    pub fn names(&self) -> String {
        let unsaved = self.saveable.then_some(copy::REVIEW_UNSENT_COMMENT);
        self.lost.iter().copied().chain(unsaved).collect::<Vec<_>>().join(", ")
    }
}
