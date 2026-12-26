use std::rc::Rc;

use gitvane_core::new_pull_request::{
    PullRequestOffer, PullRequestRequests, PullRequestSubmission,
};
use gitvane_core::pull_request_text::{PullRequestText, TextWrite};
use gpui::prelude::*;
use gpui::{AnyElement, Context};
use shared_errors::{Error, Result};
use shared_types::PushRequest;
use shared_types::provider::ProviderRepository;
use workspace_runtime::transport::TransportOperation;

use super::RepositoryView;
use crate::atoms::ActionHandler;
use crate::copy;
use crate::model::{NewPullRequestAction, PullRequestTextAction, TextTarget};
use crate::organisms::{new_pull_request_modal, pull_request_text_modal};

impl RepositoryView {
    pub(super) fn open_new_pull_request(
        &mut self,
        head_branch: String,
        published: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.load_pull_request_offer(head_branch, None, published, cx);
    }

    fn load_pull_request_offer(
        &mut self,
        head_branch: String,
        base_branch: Option<String>,
        published: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let loading = self.runtime.offer_pull_request(self.path.clone(), head_branch, base_branch);
        self.spawn_tracked(
            copy::JOB_PREPARING_PULL_REQUEST,
            loading,
            cx,
            move |view, outcome: Result<Option<PullRequestOffer>>, cx| {
                view.new_pull_request.finish_work();
                match (outcome, published) {
                    (Ok(Some(offer)), _) => view.new_pull_request.receive(offer),
                    (Ok(None), Some((remote_ref_name, expected_oid))) => {
                        view.start_pull_request(remote_ref_name, expected_oid, cx)
                    }
                    (Ok(None), None) => {
                        view.warn(copy::NEW_PR_NEEDS_PUSH, None, cx);
                    }
                    (Err(error), _) => {
                        view.report_operation_error(copy::NEW_PR_LOAD_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
    }

    fn new_pull_request_action(&mut self, action: NewPullRequestAction, cx: &mut Context<Self>) {
        match action {
            NewPullRequestAction::Base(base) => {
                if let Some(offer) = self.new_pull_request.begin_work() {
                    self.load_pull_request_offer(offer.head_branch, Some(base), None, cx);
                }
            }
            NewPullRequestAction::Push => self.push_for_new_pull_request(cx),
            NewPullRequestAction::Create => self.create_new_pull_request(cx),
            action => self.new_pull_request.apply(&action),
        }
        cx.notify();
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
                        offer.head_branch,
                        Some(offer.base_branch),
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
                        view.new_pull_request.settle(submission);
                        if submission == PullRequestSubmission::Unsure {
                            view.warn(copy::NEW_PR_UNSURE, None, cx);
                        }
                        if let PullRequestSubmission::Opened(number) = submission
                            && !requests.is_empty()
                        {
                            view.request_for_new_pull_request(repository, number, requests, cx);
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
        let asking = self.runtime.request_for_pull_request(repository, number, requests);
        self.spawn_tracked(
            copy::JOB_REQUESTING_NEW_PULL_REQUEST,
            asking,
            cx,
            move |view, outcome: Result<()>, cx| {
                if let Err(error) = outcome {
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

    pub(super) fn edit_pull_request_text(&mut self, target: TextTarget, cx: &mut Context<Self>) {
        if self.pull_request_text.reopen(&target) {
            cx.notify();
            return;
        }
        let reading = self.runtime.read_pull_request_text(target.clone());
        self.spawn_tracked(
            copy::JOB_LOADING_PR_TEXT,
            reading,
            cx,
            move |view, outcome: Result<PullRequestText>, cx| {
                match outcome {
                    Ok(text) => view.pull_request_text.receive(target, text),
                    Err(error) => {
                        view.report_operation_error(copy::PR_TEXT_LOAD_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
    }

    fn pull_request_text_action(&mut self, action: PullRequestTextAction, cx: &mut Context<Self>) {
        match action {
            PullRequestTextAction::Save => self.save_pull_request_text(cx),
            action => self.pull_request_text.apply(&action),
        }
        cx.notify();
    }

    fn save_pull_request_text(&mut self, cx: &mut Context<Self>) {
        let (target, seen, new) = match self.pull_request_text.begin_save() {
            Ok(Some(begun)) => begun,
            Ok(None) => return,
            Err(error) => {
                self.report_operation_error(copy::PR_TEXT_FAILED, &error, cx);
                return;
            }
        };
        let writing = self.runtime.write_pull_request_text(target, seen, new);
        self.spawn_tracked(
            copy::JOB_PR_TEXT,
            writing,
            cx,
            move |view, outcome: Result<TextWrite>, cx| {
                match outcome {
                    Ok(written) => {
                        if written == TextWrite::Unsure {
                            view.warn(copy::PR_TEXT_UNSURE, None, cx);
                        }
                        view.pull_request_text.finish_save(Some(written));
                        view.load_repository_pull_requests(false, cx);
                    }
                    Err(error) => {
                        view.pull_request_text.finish_save(None);
                        view.report_operation_error(copy::PR_TEXT_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
    }

    pub(super) fn pull_request_text_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = cx.entity().downgrade();
        let handler: ActionHandler<PullRequestTextAction> = Rc::new(move |action, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.pull_request_text_action(action, cx));
            }
        });
        pull_request_text_modal(
            &self.pull_request_text,
            &self.new_pull_request_modal.focus,
            &self.new_pull_request_modal.scroll,
            &handler,
        )
    }
}
