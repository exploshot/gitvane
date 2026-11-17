use gpui::{Context, Pixels, Point};
use shared_types::TrackerIssueOutcome;

use super::RepositoryView;
use crate::copy;

impl RepositoryView {
    pub(super) fn open_issue_card(
        &mut self,
        key: &str,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.card.dismiss();
        self.pill_card.dismiss();
        self.pill_card.track_pointer(pointer);
        let generation = self.issue_pill.begin();
        let key = key.to_owned();
        let working = self.runtime.issue_preview(self.path.clone(), key.clone());
        self.spawn_tracked(
            copy::ISSUE_PILL_JOB,
            working,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(TrackerIssueOutcome::Found { issue }) => {
                    if view.issue_pill.resolve(generation, key.clone(), *issue) {
                        view.pill_card.open_pinned(key);
                    }
                }
                Ok(refused) => {
                    if view.issue_pill.is_current(generation) {
                        view.warn(refusal_line(&refused), None, cx);
                    }
                }
                Err(error) => view.report_operation_error(copy::ISSUE_PILL_FAILURE, &error, cx),
            },
        );
        cx.notify();
    }

    pub(super) fn dismiss_issue_card(&mut self) -> bool {
        self.issue_pill.clear();
        self.pill_card.dismiss()
    }

    pub(super) fn issue_pill_card(
        &self,
    ) -> Option<(crate::model::IssueView, shared_types::TrackerIssuePreview)> {
        self.issue_pill.ready(self.pill_card.open()?)
    }
}

fn refusal_line(outcome: &TrackerIssueOutcome) -> &'static str {
    match outcome {
        TrackerIssueOutcome::Found { .. } | TrackerIssueOutcome::NotFound { .. } => {
            copy::ISSUE_PILL_NOT_FOUND
        }
        TrackerIssueOutcome::SignInRequired { .. } => copy::ISSUE_PILL_SIGN_IN,
        TrackerIssueOutcome::Unavailable { .. } => copy::ISSUE_PILL_UNAVAILABLE,
    }
}
