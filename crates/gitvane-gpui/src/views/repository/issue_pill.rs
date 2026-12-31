use gitvane_core::issue_references::parse_issue_references;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Context, Deferred, Entity, Pixels, Point, SharedString};
use shared_errors::Error;
use shared_types::TrackerIssueOutcome;
use workspace_runtime::history_reveal::RevealOutcome;

use super::RepositoryView;
use crate::copy;
use crate::jobs::{is_live_duplicate, retry_superseded};
use crate::model::{CardTarget, CardView, PillCardBody, RepositorySubview};
use crate::molecules::{
    IssueClick, IssueOpen, SourcePick, SourcePicker, TicketHover, TitleLinks, hovercard_host,
    issue_hovercard, issue_hovercard_loading, keyed_hover,
};
use crate::theme;
use crate::views::CardOpened;

const ISSUE_SOURCES_EMPTY: &str = "no tracker returned an outcome for this issue";

#[derive(Clone, Copy)]
enum IssueCardOrigin {
    Click,
    Hover,
}

impl RepositoryView {
    pub fn markdown_link_target(&self, url: &str) -> Option<CardTarget> {
        match url.strip_prefix(crate::model::GITVANE_ISSUE_LINK_SCHEME) {
            Some(key) => Some(CardTarget::Reference(key.to_owned())),
            None => self.settings.markdown_link_target(url),
        }
    }

    pub fn open_issue(
        &mut self,
        key: &str,
        click: IssueClick,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        match click {
            IssueClick::Card => self.open_issue_card(key, pointer, cx),
            IssueClick::Navigate
                if provider_reference(key)
                    .is_some_and(|(_, _, repository)| repository.is_some()) =>
            {
                let Some((number, merge_request, repository)) = provider_reference(key) else {
                    return;
                };
                let reading = self.runtime.provider_reference(
                    self.path.clone(),
                    number,
                    merge_request,
                    repository,
                );
                let key = key.to_owned();
                self.spawn_tracked(
                    copy::PROVIDER_REFERENCE_JOB.as_str(),
                    reading,
                    cx,
                    move |view, outcome, cx| match outcome {
                        Ok(reference) => match CardView::of(&reference, &key) {
                            Some(card) => view.open_issue(
                                &key,
                                IssueClick::OpenCard(card.target),
                                pointer,
                                cx,
                            ),
                            None => view.warn(copy::ISSUE_PROVIDER_URL_REFUSED, None, cx),
                        },
                        Err(error) => {
                            view.report_read_error(copy::PROVIDER_REFERENCE_FAILURE, &error, cx)
                        }
                    },
                );
            }
            IssueClick::Navigate | IssueClick::OpenCard(CardTarget::Issue) => {
                if let Some(PillCardBody::Tracker(issue)) = self.issue_pill.ready(key).cloned() {
                    self.open_tracker_reference(*issue, cx);
                } else {
                    self.open_issue_in_list(key, None, cx);
                }
            }
            IssueClick::OpenCard(CardTarget::PullRequest(number)) => {
                self.dismiss_issue_cards();
                self.show_repository_pull_request(number, cx);
            }
            IssueClick::OpenCard(CardTarget::Link(url)) => self.open_browser_job(
                copy::PROVIDER_REFERENCE_JOB.as_str(),
                copy::PROVIDER_REFERENCE_FAILURE.as_str(),
                async move { Ok(url) },
                cx,
            ),
            IssueClick::OpenCard(CardTarget::Reference(key)) => {
                self.open_issue(&key, IssueClick::Navigate, pointer, cx)
            }
            IssueClick::OpenCard(CardTarget::Commit { oid, url }) => {
                self.open_linked_commit(oid, url, cx)
            }
        }
    }

    fn open_linked_commit(&mut self, oid: String, url: String, cx: &mut Context<Self>) {
        let prefix = oid.to_ascii_lowercase();
        if self.graph.locate(&prefix).is_some() {
            self.show_subview(RepositorySubview::History, cx);
            self.reveal_commit(&prefix, cx);
            return;
        }
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let pinned_sha = self.graph.pinned_sha().map(str::to_owned);
        let seed_filter = self.graph.seed_filter();
        let resolving = retry_superseded(move || {
            runtime.reveal_commit(
                path.clone(),
                oid.clone(),
                None,
                pinned_sha.clone(),
                seed_filter.clone(),
            )
        });
        self.spawn_tracked(
            copy::JOB_REVEALING_COMMIT.as_str(),
            resolving,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok((oid, reveal @ RevealOutcome::Window(_))) if oid.starts_with(&prefix) => {
                        view.show_subview(RepositorySubview::History, cx);
                        view.begin_reveal(cx);
                        view.history_job_id(cx);
                        view.apply_reveal(
                            view.reveal_generation,
                            &oid,
                            Ok((oid.clone(), reveal)),
                            cx,
                        );
                        return;
                    }
                    Ok(_) => {}
                    Err(error) if is_live_duplicate(&error) => return,
                    Err(
                        Error::RevisionNotFound { .. }
                        | Error::RevisionAmbiguous { .. }
                        | Error::RevisionNotCommit { .. }
                        | Error::RevisionInvalid { .. },
                    ) => {}
                    Err(error) => {
                        view.report_operation_error(copy::MARKDOWN_LINK_OPEN_FAILED, &error, cx)
                    }
                }
                crate::views::open_external(
                    Ok(Some(url)),
                    copy::MARKDOWN_LINK_OPEN_FAILED.as_str(),
                    &view.messages,
                    None,
                    cx,
                );
            },
        );
    }

    fn open_issue_card(&mut self, key: &str, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        self.dismiss_issue_cards();
        self.issues.clear_request();
        self.pill_card.track_pointer(pointer);
        self.pill_card.open_pinned(key.to_owned());
        self.load_issue_card(key, IssueCardOrigin::Click, cx);
    }

    pub(super) fn dismiss_issue_cards(&mut self) {
        self.card.dismiss();
        self.blame_card.dismiss();
        self.pill_card.dismiss();
    }

    pub fn ticket_card_key(&self) -> Option<&str> {
        self.pill_card.hovered()
    }

    pub fn point_ticket(
        &mut self,
        keys: &[SharedString],
        over: Option<usize>,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let Some(key) = over.and_then(|index| keys.get(index)) {
            return self.hover_pill_card(key, true, pointer, cx);
        }
        let left = self
            .pill_card
            .pointed()
            .filter(|key| keys.iter().any(|shown| shown.as_ref() == *key))
            .map(str::to_owned);
        if let Some(key) = left {
            self.hover_pill_card(&key, false, pointer, cx);
        }
    }

    pub(crate) fn ticket_hover(entity: &Entity<Self>) -> TicketHover {
        let entity = entity.clone();
        Rc::new(move |keys: &[SharedString], over, pointer, cx: &mut App| {
            entity.update(cx, |view, cx| view.point_ticket(keys, over, pointer, cx));
        })
    }

    pub(crate) fn title_links(&self, entity: &Entity<Self>) -> TitleLinks {
        let (prefixes, provider_path) = self.settings.shared_issue_binding();
        let (on_open, on_hover) = self.card_actions(entity);
        TitleLinks { prefixes, provider_path, on_open, on_hover }
    }

    pub(crate) fn issue_card_host(
        &self,
        entity: &Entity<Self>,
        on_open: &IssueOpen,
    ) -> Option<Deferred> {
        let key = self.pill_card.open()?.to_owned();
        let panel = match self.issue_pill_card() {
            Some(card) => {
                let open = Rc::clone(on_open);
                let target = card.target.clone();
                let clicked = key.clone();
                issue_hovercard(
                    &card,
                    self.issue_pill_sources(entity).as_ref(),
                    Box::new(move |_, window, cx| {
                        let click = IssueClick::OpenCard(target.clone());
                        open(&clicked, click, window.mouse_position(), cx)
                    }),
                )
                .into_any_element()
            }
            None => issue_hovercard_loading().into_any_element(),
        };
        let on_hover = keyed_hover(&Self::hover_action(entity, Self::hover_pill_card), &key);
        let anchor = self.pill_card.anchor();
        let dismiss = Self::view_action(entity, Self::dismiss_ticket_card);
        Some(hovercard_host(panel, theme::COMMIT_CARD_WIDTH_PX, anchor, on_hover, Some(dismiss)))
    }

    pub(crate) fn dismiss_ticket_card(&mut self, cx: &mut Context<Self>) {
        if self.dismiss_issue_card() {
            cx.notify();
        }
    }

    pub(super) fn hover_pill_card(
        &mut self,
        key: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let opened: CardOpened<Self> = Self::begin_issue_card;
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
        if let Some((number, merge_request, repository)) = provider_reference(&key) {
            let resolving = self.runtime.provider_reference(
                self.path.clone(),
                number,
                merge_request,
                repository,
            );
            self.spawn_tracked(
                copy::PROVIDER_REFERENCE_JOB.as_str(),
                resolving,
                cx,
                move |view, outcome, cx| match outcome {
                    Ok(reference) => match CardView::of(&reference, &key) {
                        Some(card) => {
                            let bodies = vec![PillCardBody::Provider(card)];
                            view.finish_issue_lookup(generation, key, Some(bodies), origin, cx);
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
        let working = self.runtime.issue_sources(self.path.clone(), key.clone());
        self.spawn_tracked(copy::ISSUE_PILL_JOB.as_str(), working, cx, move |view, outcome, cx| {
            match outcome {
                Ok(outcomes) => {
                    let bodies = outcomes
                        .iter()
                        .filter_map(|outcome| match outcome {
                            TrackerIssueOutcome::Found { issue } => {
                                Some(PillCardBody::Tracker(issue.clone()))
                            }
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    if !bodies.is_empty() {
                        view.finish_issue_lookup(generation, key, Some(bodies), origin, cx);
                        return;
                    }
                    let clicked = view.issue_pill.take_clicked(generation, &key)
                        || matches!(origin, IssueCardOrigin::Click);
                    if view.finish_issue_lookup(generation, key, None, origin, cx) && clicked {
                        match outcomes.first() {
                            Some(first) => view.warn(refusal_line(first), None, cx),
                            None => view.report_operation_error(
                                copy::ISSUE_PILL_FAILURE,
                                &Error::Validation { reason: ISSUE_SOURCES_EMPTY.to_owned() },
                                cx,
                            ),
                        }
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
            }
        });
        cx.notify();
    }

    fn finish_issue_lookup(
        &mut self,
        generation: u64,
        key: String,
        bodies: Option<Vec<PillCardBody>>,
        origin: IssueCardOrigin,
        cx: &mut Context<Self>,
    ) -> bool {
        let failed = bodies.is_none();
        let settled = match bodies {
            Some(bodies) => self.issue_pill.resolve(generation, key.clone(), bodies),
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

    fn issue_pill_card(&self) -> Option<CardView> {
        let body = self.issue_pill.ready(self.pill_card.open()?)?;
        let branches = match body {
            PillCardBody::Tracker(issue) => self.issues.branches_mentioning(&issue.issue_id),
            PillCardBody::Provider(_) => Vec::new(),
        };
        Some(body.card(branches))
    }
}

impl RepositoryView {
    fn issue_pill_sources(&self, entity: &Entity<Self>) -> Option<SourcePicker> {
        let key = self.pill_card.open()?.to_owned();
        let items = self.issue_pill.sources(&key, |id| self.issues.connection_label(id));
        if items.len() < 2 {
            return None;
        }
        let entity = entity.clone();
        let on_pick: SourcePick = Rc::new(move |index, cx| {
            let key = key.clone();
            entity.update(cx, |view, cx| {
                view.issue_pill.choose(&key, index);
                cx.notify();
            });
        });
        Some(SourcePicker { items, on_pick })
    }
}

fn provider_reference(key: &str) -> Option<(u64, bool, Option<String>)> {
    parse_issue_references(key).into_iter().find_map(|reference| {
        reference
            .provider_number()
            .map(|number| (number, reference.is_merge_request(), reference.repository))
    })
}

pub(super) fn refusal_line(outcome: &TrackerIssueOutcome) -> ::texts::Text {
    match outcome {
        TrackerIssueOutcome::Found { .. } | TrackerIssueOutcome::NotFound { .. } => {
            copy::ISSUE_PILL_NOT_FOUND
        }
        TrackerIssueOutcome::SignInRequired { .. } => copy::ISSUE_PILL_SIGN_IN,
        TrackerIssueOutcome::Unavailable { .. } => copy::ISSUE_PILL_UNAVAILABLE,
    }
}
