use gitvane_core::issue_references::parse_issue_references;
use gpui::{Context, Pixels, Point};
use shared_types::TrackerIssueOutcome;

use super::RepositoryView;
use crate::copy;
use crate::model::is_browsable;

impl RepositoryView {
    pub(super) fn open_issue_card(
        &mut self,
        key: &str,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.card.dismiss();
        self.pill_card.dismiss();
        let provider = parse_issue_references(key).into_iter().find_map(|reference| {
            reference.provider_number().map(|number| (number, reference.is_merge_request()))
        });
        if let Some((number, merge_request)) = provider {
            self.open_provider_reference(number, merge_request, cx);
            return;
        }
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

    fn open_provider_reference(
        &mut self,
        number: u64,
        merge_request: bool,
        cx: &mut Context<Self>,
    ) {
        let resolving =
            self.runtime.provider_reference_url(self.path.clone(), number, merge_request);
        self.spawn_tracked(copy::PROVIDER_REFERENCE_JOB, resolving, cx, |view, outcome, cx| {
            match outcome {
                Ok(url) if is_browsable(&url) => cx.open_url(&url),
                Ok(_) => view.warn(copy::ISSUE_PROVIDER_URL_REFUSED, None, cx),
                Err(error) => {
                    view.report_operation_error(copy::PROVIDER_REFERENCE_FAILURE, &error, cx)
                }
            }
        });
    }

    pub(super) fn dismiss_issue_card(&mut self) -> bool {
        self.issue_pill.clear();
        self.pill_card.dismiss()
    }

    pub(super) fn issue_pill_card(
        &self,
    ) -> Option<(crate::model::IssueView, shared_types::TrackerIssuePreview)> {
        let (mut view, issue) = self.issue_pill.ready(self.pill_card.open()?)?;
        view.branches = self.issues.branches_mentioning(&issue.issue_id);
        Some((view, issue))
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
