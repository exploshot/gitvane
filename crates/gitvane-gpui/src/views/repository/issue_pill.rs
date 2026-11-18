use gitvane_core::issue_references::parse_issue_references;
use std::time::Duration;

use gpui::{AsyncApp, Context, Pixels, Point, WeakEntity};
use shared_types::TrackerIssueOutcome;

use super::RepositoryView;
use crate::copy;
use crate::model::{CardView, PillCardBody};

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
        if matches!(origin, IssueCardOrigin::Click) {
            self.card.dismiss();
            self.pill_card.dismiss();
        }
        self.pill_card.track_pointer(pointer);
        let hover_epoch = self.pill_card.epoch();
        let key = key.to_owned();
        let Some(generation) = self.issue_pill.begin(&key) else {
            self.reveal_issue_card(key, origin, hover_epoch);
            cx.notify();
            return;
        };
        if let Some((number, merge_request)) = provider_reference(&key) {
            let resolving =
                self.runtime.provider_reference(self.path.clone(), number, merge_request);
            self.spawn_tracked(
                copy::PROVIDER_REFERENCE_JOB,
                resolving,
                cx,
                move |view, outcome, cx| match outcome {
                    Ok(reference) => match CardView::of(&reference, &key) {
                        Some(card) => view.show_issue_card(
                            generation,
                            key,
                            PillCardBody::Provider(card),
                            origin,
                            hover_epoch,
                        ),
                        None => view.warn(copy::ISSUE_PROVIDER_URL_REFUSED, None, cx),
                    },
                    Err(error) => {
                        view.report_operation_error(copy::PROVIDER_REFERENCE_FAILURE, &error, cx)
                    }
                },
            );
            cx.notify();
            return;
        }
        let working = self.runtime.issue_preview(self.path.clone(), key.clone());
        self.spawn_tracked(
            copy::ISSUE_PILL_JOB,
            working,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(TrackerIssueOutcome::Found { issue }) => view.show_issue_card(
                    generation,
                    key,
                    PillCardBody::Tracker(issue),
                    origin,
                    hover_epoch,
                ),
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

    fn show_issue_card(
        &mut self,
        generation: u64,
        key: String,
        body: PillCardBody,
        origin: IssueCardOrigin,
        hover_epoch: u64,
    ) {
        if self.issue_pill.resolve(generation, key.clone(), body) {
            self.reveal_issue_card(key, origin, hover_epoch);
        }
    }

    fn reveal_issue_card(&mut self, key: String, origin: IssueCardOrigin, hover_epoch: u64) {
        match origin {
            IssueCardOrigin::Click => self.pill_card.open_pinned(key),
            IssueCardOrigin::Hover => {
                self.pill_card.open_hovered(key, hover_epoch);
            }
        }
    }

    pub(super) fn hover_issue_pill(
        &mut self,
        key: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if entered {
            self.card.dismiss();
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

    pub(super) fn release_issue_card(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        if self.pill_card.pinned() {
            return;
        }
        match self.pill_card.open().map(str::to_owned) {
            Some(key) => self.hover_issue_pill(&key, false, pointer, cx),
            None => {
                self.pill_card.dismiss();
            }
        }
    }

    pub(super) fn dismiss_issue_card(&mut self) -> bool {
        self.issue_pill.clear();
        self.pill_card.dismiss()
    }

    pub(super) fn issue_pill_card(&self) -> Option<CardView> {
        let body = self.issue_pill.ready(self.pill_card.open()?)?;
        let branches = match body {
            PillCardBody::Tracker(issue) => self.issues.branches_mentioning(&issue.issue_id),
            PillCardBody::Provider(_) => Vec::new(),
        };
        Some(body.card(branches))
    }
}

fn provider_reference(key: &str) -> Option<(u64, bool)> {
    parse_issue_references(key).into_iter().find_map(|reference| {
        reference.provider_number().map(|number| (number, reference.is_merge_request()))
    })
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
