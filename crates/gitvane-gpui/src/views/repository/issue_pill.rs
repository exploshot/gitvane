use gitvane_core::issue_references::parse_issue_references;
use gpui::{Context, Pixels, Point};
use shared_types::TrackerIssueOutcome;

use super::RepositoryView;
use super::commit_card::CardOpened;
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
        self.card.dismiss();
        self.blame_card.dismiss();
        self.pill_card.dismiss();
        self.pill_card.track_pointer(pointer);
        self.pill_card.open_pinned(key.to_owned());
        self.load_issue_card(key, IssueCardOrigin::Click, cx);
    }

    pub(super) fn hover_pill_card(
        &mut self,
        key: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let opened: CardOpened = Self::begin_issue_card;
        self.hover_card(|view| &mut view.pill_card, key, entered, pointer, Some(opened), cx);
    }

    pub(super) fn begin_issue_card(&mut self, key: &str, cx: &mut Context<Self>) {
        self.load_issue_card(key, IssueCardOrigin::Hover, cx);
    }

    fn load_issue_card(&mut self, key: &str, origin: IssueCardOrigin, cx: &mut Context<Self>) {
        let key = key.to_owned();
        let Some(generation) = self.issue_pill.begin(&key) else {
            if matches!(origin, IssueCardOrigin::Click) {
                self.issue_pill.mark_clicked(&key);
            }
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
                        Some(card) => {
                            let body = PillCardBody::Provider(card);
                            view.finish_issue_lookup(generation, key, Some(body), origin, cx);
                        }
                        None => {
                            if view.finish_issue_lookup(generation, key, None, origin, cx) {
                                view.warn(copy::ISSUE_PROVIDER_URL_REFUSED, None, cx);
                            }
                        }
                    },
                    Err(error) => {
                        if view.finish_issue_lookup(generation, key, None, origin, cx) {
                            view.report_operation_error(
                                copy::PROVIDER_REFERENCE_FAILURE,
                                &error,
                                cx,
                            );
                        }
                    }
                },
            );
            cx.notify();
            return;
        }
        let working = self.runtime.issue_preview(self.path.clone(), key.clone(), None);
        self.spawn_tracked(
            copy::ISSUE_PILL_JOB,
            working,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(TrackerIssueOutcome::Found { issue }) => {
                    let body = PillCardBody::Tracker(issue);
                    view.finish_issue_lookup(generation, key, Some(body), origin, cx);
                }
                Ok(refused) => {
                    let clicked = view.issue_pill.take_clicked(generation, &key)
                        || matches!(origin, IssueCardOrigin::Click);
                    if view.finish_issue_lookup(generation, key, None, origin, cx) && clicked {
                        view.warn(refusal_line(&refused), None, cx);
                    }
                }
                Err(error) => {
                    if view.finish_issue_lookup(generation, key, None, origin, cx) {
                        match origin {
                            IssueCardOrigin::Hover => {
                                view.report_read_error(copy::ISSUE_PILL_FAILURE, &error, cx)
                            }
                            IssueCardOrigin::Click => {
                                view.report_operation_error(copy::ISSUE_PILL_FAILURE, &error, cx)
                            }
                        }
                    }
                }
            },
        );
        cx.notify();
    }

    fn finish_issue_lookup(
        &mut self,
        generation: u64,
        key: String,
        body: Option<PillCardBody>,
        origin: IssueCardOrigin,
        cx: &mut Context<Self>,
    ) -> bool {
        let failed = body.is_none();
        let settled = match body {
            Some(body) => self.issue_pill.resolve(generation, key.clone(), body),
            None => self.issue_pill.fail(generation, &key),
        };
        let open = self.pill_card.open() == Some(key.as_str());
        match (settled, failed, open) {
            (true, true, true) => self.pill_card.close(),
            (false, _, true) => self.load_issue_card(&key, origin, cx),
            _ => {}
        }
        settled && failed
    }

    pub(super) fn release_issue_card(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        if self.pill_card.pinned() {
            return;
        }
        match self.pill_card.open().map(str::to_owned) {
            Some(key) => self.hover_pill_card(&key, false, pointer, cx),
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

pub(super) fn refusal_line(outcome: &TrackerIssueOutcome) -> &'static str {
    match outcome {
        TrackerIssueOutcome::Found { .. } | TrackerIssueOutcome::NotFound { .. } => {
            copy::ISSUE_PILL_NOT_FOUND
        }
        TrackerIssueOutcome::SignInRequired { .. } => copy::ISSUE_PILL_SIGN_IN,
        TrackerIssueOutcome::Unavailable { .. } => copy::ISSUE_PILL_UNAVAILABLE,
    }
}
