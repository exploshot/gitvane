use std::path::PathBuf;

use gpui::{Context, EventEmitter};
use shared_types::branch_integration::BranchIntegrationRequest;
use shared_types::flow::FlowExecution;
use workspace_runtime::release_service::pull_request_offer;

use super::AgentsView;
use super::reload_state::RunsJob;
use crate::copy;
use crate::model::{FlowTab, ReleaseStartAction, release_conflict};

pub enum ReleaseFollowUp {
    Conflict { path: PathBuf, request: Box<BranchIntegrationRequest> },
    PullRequest { path: PathBuf, source: String, target: String },
}

impl EventEmitter<ReleaseFollowUp> for AgentsView {}

impl AgentsView {
    pub(super) fn release_action(&mut self, action: ReleaseStartAction, cx: &mut Context<Self>) {
        match action {
            ReleaseStartAction::Preview => self.preview_release(cx),
            ReleaseStartAction::Approve => self.approve_release(cx),
            ReleaseStartAction::Close => self.model.close_release(),
            ReleaseStartAction::Continue(id) => {
                self.model.continue_release(&id);
                self.preview_release(cx);
            }
            ReleaseStartAction::OpenConflict(id) => {
                if let Some(execution) = self.model.runs().execution(&id) {
                    emit_conflict(execution, cx);
                }
            }
            ReleaseStartAction::OpenPullRequest(id) => {
                if let Some(execution) = self.model.runs().execution(&id)
                    && let Some(offer) = pull_request_offer(execution)
                {
                    cx.emit(ReleaseFollowUp::PullRequest {
                        path: PathBuf::from(&execution.package.repository_path),
                        source: offer.source_branch,
                        target: offer.target_branch,
                    });
                }
            }
        }
    }

    pub(super) fn preview_release(&mut self, cx: &mut Context<Self>) {
        let Some((subject, path, tag_name)) = self.model.release_mut().begin_load() else {
            return;
        };
        let work = self.backend.release_preview(subject, path, tag_name);
        let job = RunsJob::pending(
            copy::JOB_RELEASE_PREVIEW,
            copy::RELEASE_PREVIEW_FAILED,
            copy::FLOWS_START_GROUP,
        )
        .failing(|view| view.model.release_mut().finish_load());
        self.runs_job(
            job,
            work,
            |view, (preview, digest), _| view.model.receive_release_preview(preview, digest),
            cx,
        );
    }

    fn approve_release(&mut self, cx: &mut Context<Self>) {
        let release = self.model.release_mut();
        let path = release.path().to_owned();
        let tag_name = release.tag_name();
        let Some((subject, digest, commands)) = release.begin_approval() else {
            return;
        };
        let work = self.backend.release_approve(subject, path, tag_name, digest, commands);
        let job = RunsJob::pending(
            copy::JOB_RELEASE_RUN,
            copy::RELEASE_RUN_FAILED,
            copy::FLOWS_START_GROUP,
        )
        .failing(|view| view.model.release_mut().finish_load());
        self.runs_job(
            job,
            work,
            |view, execution, cx| {
                view.model.close_release();
                emit_conflict(&execution, cx);
                let flow_id = execution.flow_id.clone();
                view.model.select_tab(FlowTab::Runs);
                view.model.show_started(execution);
                view.load_runs(flow_id, cx);
            },
            cx,
        );
    }
}

fn emit_conflict(execution: &FlowExecution, cx: &mut Context<AgentsView>) {
    if let Some(request) = release_conflict(execution) {
        cx.emit(ReleaseFollowUp::Conflict {
            path: PathBuf::from(&execution.package.repository_path),
            request: Box::new(request),
        });
    }
}
