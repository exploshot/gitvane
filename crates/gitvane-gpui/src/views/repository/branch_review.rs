use gitvane_core::stack_plan::local_branch_names;
use gpui::{Context, Stateful};

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::model::{BranchReviewAction, BranchReviewWrite};
use crate::organisms::{BranchReviewHandler, branch_review_panel};
use crate::views::bind;

impl RepositoryView {
    pub(super) fn open_branch_review(&mut self, cx: &mut Context<Self>) {
        if !self.close_panels(cx) {
            return;
        }
        let head = match &self.state {
            RepositoryState::Ready(data) => data.head_branch().map(|branch| branch.name.clone()),
            _ => None,
        };
        self.branch_review.open(head);
    }

    pub(super) fn branch_review_action(
        &mut self,
        action: BranchReviewAction,
        cx: &mut Context<Self>,
    ) {
        let write = match action {
            BranchReviewAction::Close => {
                self.branch_review.close();
                cx.notify();
                return;
            }
            BranchReviewAction::Edit(field, text) => {
                self.branch_review.set_text(field, text);
                cx.notify();
                return;
            }
            BranchReviewAction::Menu(open) => {
                self.branch_review.menu = open;
                cx.notify();
                return;
            }
            BranchReviewAction::Select(thread) => {
                self.branch_review.select(thread);
                cx.notify();
                return;
            }
            BranchReviewAction::Load => Ok(None),
            BranchReviewAction::OpenThread => self.branch_review.open_thread_write().map(Some),
            BranchReviewAction::Reply => self.branch_review.reply_write().map(Some),
            BranchReviewAction::Resolve(thread, resolved) => {
                Ok(Some(BranchReviewWrite::Resolve { thread, resolved }))
            }
            BranchReviewAction::Verdict(verdict) => Ok(Some(BranchReviewWrite::Verdict(verdict))),
        };
        let branch = match &write {
            Ok(Some(_)) => self.branch_review.loaded_branch(),
            _ => self.branch_review.branch(),
        };
        match (branch, write) {
            (Ok(branch), Ok(write)) => self.run_branch_review(branch, write, cx),
            (Err(refusal), _) | (_, Err(refusal)) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn run_branch_review(
        &mut self,
        branch: String,
        write: Option<BranchReviewWrite>,
        cx: &mut Context<Self>,
    ) {
        let wrote = write.is_some();
        let reading = self.runtime.branch_review(self.path.clone(), branch, write);
        self.spawn_tracked(
            copy::JOB_BRANCH_REVIEW.as_str(),
            reading,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok(snapshot) => view.branch_review.accept(snapshot, wrote),
                    Err(error) => {
                        view.report_operation_error(copy::BRANCH_REVIEW_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
    }

    pub(super) fn branch_review_panel(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<gpui::Div>> {
        if !self.branch_review.is_open() {
            return None;
        }
        let branches = local_branch_names(&self.repository_data()?.branches);
        let handler: BranchReviewHandler = bind(&cx.entity(), Self::branch_review_action);
        Some(branch_review_panel(&self.branch_review, &branches, &handler))
    }
}
