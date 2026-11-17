use gitvane_core::issue_references::parse_issue_references;
use std::time::Duration;

use gpui::{AsyncApp, Context, Pixels, Point, WeakEntity};
use shared_types::TrackerIssueOutcome;

use super::RepositoryView;
use crate::copy;
use crate::model::is_browsable;

#[derive(Clone, Copy)]
enum IssueCardOrigin {
    Click,
    Hover,
}

impl RepositoryView {
    pub(super) fn open_issue_card(
        &mut self,
        key: &str,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.load_issue_card(key, pointer, IssueCardOrigin::Click, cx);
    }

    fn load_issue_card(
        &mut self,
        key: &str,
        pointer: Point<Pixels>,
        origin: IssueCardOrigin,
        cx: &mut Context<Self>,
    ) {
        self.card.dismiss();
        self.pill_card.dismiss();
        let provider = provider_reference(key);
        if let Some((number, merge_request)) = provider {
            self.open_provider_reference(number, merge_request, cx);
            return;
        }
        self.pill_card.track_pointer(pointer);
        let hover_epoch = self.pill_card.epoch();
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
                        match origin {
                            IssueCardOrigin::Click => view.pill_card.open_pinned(key),
                            IssueCardOrigin::Hover => {
                                view.pill_card.open_hovered(key, hover_epoch);
                            }
                        }
                    }
                }
                Ok(_) if matches!(origin, IssueCardOrigin::Hover) => {}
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

    pub(super) fn hover_issue_pill(
        &mut self,
        key: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if is_provider_reference(key) {
            return;
        }
        let Some(timer) = self.pill_card.hover(key, entered) else {
            return;
        };
        let key = key.to_owned();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(timer.delay_ms)).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                if !view.pill_card.confirms(timer) {
                    return;
                }
                if timer.show {
                    view.load_issue_card(&key, pointer, IssueCardOrigin::Hover, cx);
                } else {
                    view.pill_card.settle(timer, key);
                    cx.notify();
                }
            });
        })
        .detach();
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

fn provider_reference(key: &str) -> Option<(u64, bool)> {
    parse_issue_references(key).into_iter().find_map(|reference| {
        reference.provider_number().map(|number| (number, reference.is_merge_request()))
    })
}

fn is_provider_reference(key: &str) -> bool {
    provider_reference(key).is_some()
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
