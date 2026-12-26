use std::rc::Rc;

use gitvane_core::new_pull_request::{
    HeadChoice, HeadState, PullRequestOffer, PullRequestRequests, PullRequestSubmission,
};
use gpui::prelude::*;
use gpui::{AnyElement, Context};
use shared_errors::{Error, Result};
use shared_types::PushRequest;
use shared_types::provider::{ProviderRepository, ProviderReviewerCandidate};
use workspace_runtime::transport::TransportOperation;

use super::RepositoryView;
use crate::atoms::ActionHandler;
use crate::copy;
use crate::model::{CommandKind, NewPullRequestAction};
use crate::organisms::new_pull_request_modal;
use crate::views::open_external;

impl RepositoryView {
    pub(super) fn open_new_pull_request(
        &mut self,
        head: HeadChoice,
        published: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.new_pull_request.begin_load() {
            self.load_pull_request_offer(head, (None, None), published, cx);
        }
    }

    fn load_pull_request_offer(
        &mut self,
        head: HeadChoice,
        choice: (Option<String>, Option<String>),
        published: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let loading = self.runtime.offer_pull_request(self.path.clone(), head, choice);
        self.spawn_tracked(
            copy::JOB_PREPARING_PULL_REQUEST,
            loading,
            cx,
            move |view, outcome: Result<Option<PullRequestOffer>>, cx| {
                view.new_pull_request.finish_work();
                match (outcome, published) {
                    (Ok(Some(offer)), _) => view.show_pull_request_offer(offer, cx),
                    (Ok(None), Some((remote_ref_name, expected_oid))) => {
                        view.start_pull_request(remote_ref_name, expected_oid, cx)
                    }
                    (Ok(None), None) => view.warn(copy::NEW_PR_NEEDS_PUSH, None, cx),
                    (Err(error), _) => {
                        view.report_operation_error(copy::NEW_PR_LOAD_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
    }

    fn show_pull_request_offer(&mut self, offer: PullRequestOffer, cx: &mut Context<Self>) {
        if self.new_pull_request.shown().is_none() {
            self.new_pull_request_modal.open();
        }
        if offer.head_state == HeadState::Diverged {
            self.warn(copy::NEW_PR_DIVERGED, None, cx);
        }
        if let Err(detail) = &offer.labels {
            self.warn(copy::NEW_PR_LABELS_UNAVAILABLE, Some(detail.clone()), cx);
        }
        self.new_pull_request.receive(offer);
    }

    fn new_pull_request_action(&mut self, action: NewPullRequestAction, cx: &mut Context<Self>) {
        match action {
            NewPullRequestAction::Base(base) => {
                if let Some(offer) = self.new_pull_request.begin_work() {
                    let choice = (Some(base), Some(offer.repository.full_path.clone()));
                    self.load_pull_request_offer(head_of(&offer), choice, None, cx);
                }
            }
            NewPullRequestAction::Target(target) => {
                if let Some(offer) = self.new_pull_request.begin_work() {
                    let choice = (None, Some(target));
                    self.load_pull_request_offer(head_of(&offer), choice, None, cx);
                }
            }
            NewPullRequestAction::OpenExisting => self.open_existing_pull_request(cx),
            NewPullRequestAction::Push => self.push_for_new_pull_request(cx),
            NewPullRequestAction::ShowPush => self.open_push_for_new_pull_request(cx),
            NewPullRequestAction::Create => self.create_new_pull_request(cx),
            action @ NewPullRequestAction::EditReviewer(_) => {
                self.new_pull_request.apply(&action);
                self.search_new_pull_request_reviewers(cx);
            }
            action => self.new_pull_request.apply(&action),
        }
        cx.notify();
    }

    fn open_existing_pull_request(&mut self, cx: &mut Context<Self>) {
        let Some((_, web_url)) = self.new_pull_request.already_open() else {
            return;
        };
        let url = web_url.to_owned();
        self.new_pull_request.apply(&NewPullRequestAction::OpenExisting);
        open_external(Ok(Some(url)), copy::NEW_PR_OPEN_FAILED, &self.messages, None, cx);
    }

    fn search_new_pull_request_reviewers(&mut self, cx: &mut Context<Self>) {
        let Some((repository, query)) = self.new_pull_request.reviewer_query() else {
            return;
        };
        let searching = self.runtime.reviewers_for(repository, query.clone());
        self.spawn_tracked(
            copy::JOB_SEARCHING_REVIEWERS,
            searching,
            cx,
            move |view, outcome: Result<Vec<ProviderReviewerCandidate>>, cx| {
                match outcome {
                    Ok(found) => view.new_pull_request.found_reviewers(&query, found),
                    Err(error) => view.report_operation_error(copy::NEW_PR_LOAD_FAILED, &error, cx),
                }
                cx.notify();
            },
        );
    }

    fn open_push_for_new_pull_request(&mut self, cx: &mut Context<Self>) {
        let Some(branch) = self.new_pull_request.shown().map(|offer| offer.head_branch.clone())
        else {
            return;
        };
        let Some((remotes, _)) = self.command_context() else {
            return;
        };
        self.new_pull_request.apply(&NewPullRequestAction::ShowPush);
        match self.commands.run(CommandKind::Push, &remotes, Some(&branch)) {
            Ok(plan) => self.spawn_command(vec![plan], None, cx),
            Err(refusal) => self.refuse_command(refusal, cx),
        }
    }

    fn push_for_new_pull_request(&mut self, cx: &mut Context<Self>) {
        let Some(offer) = self.new_pull_request.begin_work() else {
            return;
        };
        let request = PushRequest {
            remote_name: offer.remote_name.clone(),
            branch_name: offer.head_branch.clone(),
        };
        let pushing =
            self.runtime.transport(self.path.clone(), TransportOperation::Push { request }, None);
        let pushing = async move { pushing.await?.result.map(|_| ()) };
        self.spawn_tracked(
            copy::JOB_PUSHING_NEW_PULL_REQUEST,
            pushing,
            cx,
            move |view, outcome: Result<(), Error>, cx| {
                match outcome {
                    Ok(()) => view.load_pull_request_offer(
                        head_of(&offer),
                        (Some(offer.base_branch), Some(offer.repository.full_path)),
                        None,
                        cx,
                    ),
                    Err(error) => {
                        view.new_pull_request.finish_work();
                        view.report_operation_error(copy::NEW_PR_PUSH_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
    }

    fn create_new_pull_request(&mut self, cx: &mut Context<Self>) {
        let (repository, new) = match self.new_pull_request.begin_create() {
            Ok(Some(begun)) => begun,
            Ok(None) => return,
            Err(error) => {
                self.report_operation_error(copy::NEW_PR_FAILED, &error, cx);
                return;
            }
        };
        let requests = self.new_pull_request.requests();
        let creating = self.runtime.submit_pull_request(repository.clone(), new);
        self.spawn_tracked(
            copy::JOB_CREATING_PULL_REQUEST,
            creating,
            cx,
            move |view, outcome: Result<PullRequestSubmission>, cx| {
                match outcome {
                    Ok(submission) => {
                        view.new_pull_request.settle(&submission);
                        match submission {
                            PullRequestSubmission::Opened(number) if !requests.is_empty() => {
                                view.request_for_new_pull_request(repository, number, requests, cx);
                            }
                            PullRequestSubmission::Opened(_) => {}
                            PullRequestSubmission::AlreadyOpen { number, .. } => {
                                view.warn(copy::pull_request_already_open(number), None, cx)
                            }
                            PullRequestSubmission::Unsure => {
                                view.warn(copy::NEW_PR_UNSURE, None, cx)
                            }
                        }
                        view.load_repository_pull_requests(false, cx);
                    }
                    Err(error) => {
                        view.new_pull_request.finish_work();
                        view.report_operation_error(copy::NEW_PR_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
    }

    fn request_for_new_pull_request(
        &mut self,
        repository: ProviderRepository,
        number: u64,
        requests: PullRequestRequests,
        cx: &mut Context<Self>,
    ) {
        let names = copy::requests_not_set(&requests.reviewers, &requests.labels);
        let asking = self.runtime.request_for_pull_request(repository, number, requests);
        self.spawn_tracked(
            copy::JOB_REQUESTING_NEW_PULL_REQUEST,
            asking,
            cx,
            move |view, outcome: Result<()>, cx| {
                if let Err(error) = outcome {
                    view.warn(copy::NEW_PR_REQUESTS_FAILED, Some(names), cx);
                    view.report_operation_error(copy::NEW_PR_REQUESTS_FAILED, &error, cx);
                }
                view.load_repository_pull_requests(false, cx);
            },
        );
    }

    pub(super) fn new_pull_request_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = cx.entity().downgrade();
        let handler: ActionHandler<NewPullRequestAction> = Rc::new(move |action, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.new_pull_request_action(action, cx));
            }
        });
        new_pull_request_modal(
            &self.new_pull_request,
            &self.new_pull_request_modal.focus,
            &self.new_pull_request_modal.scroll,
            &handler,
        )
    }
}

fn head_of(offer: &PullRequestOffer) -> HeadChoice {
    HeadChoice { branch: offer.head_branch.clone(), remote: Some(offer.remote_name.clone()) }
}
