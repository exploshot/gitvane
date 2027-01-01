use std::rc::Rc;

use gitvane_core::new_pull_request::{
    HeadChoice, HeadState, PullRequestOffer, PullRequestSubmission,
};
use gpui::{AnyElement, Context};
use shared_errors::Result;
use shared_types::provider::ProviderReviewerCandidate;

use super::RepositoryView;
use crate::atoms::ActionHandler;
use crate::copy;
use crate::messages::{MessageSeverity, ToastAction};
use crate::model::{CommandKind, CommandPlan, NewPullRequestAction};
use crate::organisms::new_pull_request_modal;
use crate::views::open_external;
use texts::Label;

impl RepositoryView {
    pub(super) fn open_new_pull_request(
        &mut self,
        head: HeadChoice,
        published: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.new_pull_request.begin_load() {
            self.pull_request_after_push = None;
            self.load_pull_request_offer(head, (None, None), published, cx);
        }
    }

    pub(crate) fn open_release_pull_request(
        &mut self,
        source: String,
        target: String,
        cx: &mut Context<Self>,
    ) {
        if self.new_pull_request.begin_load() {
            self.pull_request_after_push = None;
            let head = HeadChoice { branch: source, remote: None };
            self.load_pull_request_offer(head, (Some(target), None), None, cx);
        }
    }

    fn load_pull_request_offer(
        &mut self,
        head: HeadChoice,
        choice: (Option<String>, Option<String>),
        published: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let branch = head.branch.clone();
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
                    (Ok(None), None) => view.ask_for_push(branch, cx),
                    (Err(error), _) => {
                        view.report_operation_error(copy::NEW_PR_LOAD_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
    }

    fn ask_for_push(&mut self, branch: String, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let push = ToastAction::new(copy::COMMON_PUSH, move |_, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.push_branch(&branch, cx));
            }
        });
        self.messages.update(cx, |messages, cx| {
            let severity = MessageSeverity::Warning;
            messages.push_severity(severity, copy::NEW_PR_NEEDS_PUSH, None, Some(push), cx)
        });
    }

    fn push_branch(&mut self, branch: &str, cx: &mut Context<Self>) {
        let Some((remotes, _)) = self.command_context() else {
            return;
        };
        match self.commands.run(CommandKind::Push, &remotes, Some(branch)) {
            Ok(plan) => self.spawn_command(vec![plan], None, cx),
            Err(refusal) => self.refuse_command(refusal, cx),
        }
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
        if let Some(detail) = &offer.template_failure {
            self.warn(copy::NEW_PR_TEMPLATE_UNREADABLE, Some(detail.clone()), cx);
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
        open_external(
            Ok(Some(url)),
            copy::COMMON_COULD_NOT_OPEN_THE_PULL_REQUEST,
            &self.messages,
            None,
            cx,
        );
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

    fn push_for_new_pull_request(&mut self, cx: &mut Context<Self>) {
        let Some(offer) = self.new_pull_request.shown().cloned() else {
            return;
        };
        let Some((remotes, _)) = self.command_context() else {
            return;
        };
        match self.commands.push_to(&offer.remote_name, &remotes, &offer.head_branch) {
            Ok(plan) => {
                self.new_pull_request.apply(&NewPullRequestAction::Push);
                self.pull_request_after_push = Some(offer);
                self.spawn_command(vec![plan], None, cx);
            }
            Err(refusal) => self.refuse_command(refusal, cx),
        }
    }

    pub(super) fn resume_new_pull_request(&mut self, plan: &CommandPlan, cx: &mut Context<Self>) {
        let Some(offer) = self.pull_request_after_push.take_if(|offer| {
            plan.remote() == Some(offer.remote_name.as_str())
                && plan.branch() == Some(offer.head_branch.as_str())
        }) else {
            return;
        };
        if self.new_pull_request.begin_load() {
            let head = head_of(&offer);
            let choice = (Some(offer.base_branch), Some(offer.repository.full_path));
            self.load_pull_request_offer(head, choice, None, cx);
        }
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
        let not_set = copy::requests_not_set(&requests.reviewers, &requests.labels);
        let creating = self.runtime.submit_pull_request(repository, new, requests);
        self.spawn_tracked(
            copy::JOB_CREATING_PULL_REQUEST,
            creating,
            cx,
            move |view, outcome: Result<(PullRequestSubmission, Result<()>)>, cx| {
                match outcome {
                    Ok((submission, asked)) => {
                        view.new_pull_request.settle(&submission);
                        match submission {
                            PullRequestSubmission::Opened(_) => {}
                            PullRequestSubmission::AlreadyOpen { number, .. } => view.warn(
                                Label::sentence(move || copy::pull_request_already_open(number)),
                                None,
                                cx,
                            ),
                            PullRequestSubmission::Unsure => {
                                view.warn(copy::NEW_PR_UNSURE, None, cx)
                            }
                        }
                        if let Err(error) = asked {
                            view.report_operation_error(not_set, &error, cx);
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
