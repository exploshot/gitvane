use crate::element_ids;
use std::path::PathBuf;

use gpui::{Context, EventEmitter};
use shared_types::branch_integration::BranchIntegrationRequest;
use shared_types::flow::FlowExecution;
use workspace_runtime::release_service::pull_request_offer;

use super::reload_state::RunsJob;
use super::{AgentsView, report_to};
use crate::copy;
use crate::messages::MessageKind;
use crate::model::{FlowTab, ReleaseAsk, ReleaseStartAction, release_conflict};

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
            ReleaseStartAction::AskStop => {
                if let Err(error) = self.model.ask_release_stop() {
                    report_to(
                        &self.messages,
                        element_ids::FLOWS_START_GROUP,
                        MessageKind::FlowLibraryFailed,
                        None,
                        copy::RELEASE_STOP_FAILED,
                        error.to_string(),
                        cx,
                    );
                }
            }
            ReleaseStartAction::KeepOpen => self.model.release.keep_open(),
            ReleaseStartAction::Stop { put_back } => self.stop_release(put_back, cx),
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
        let Some(asked) = self.model.release.begin_load() else {
            return;
        };
        let work = self.backend.release_preview(
            asked.subject.clone(),
            asked.path.clone(),
            asked.tag_name.clone(),
        );
        let job = RunsJob::pending(
            copy::JOB_RELEASE_PREVIEW.as_str(),
            copy::RELEASE_PREVIEW_FAILED.as_str(),
            element_ids::FLOWS_START_GROUP,
        )
        .failing(|view| view.model.release.finish_load());
        self.runs_job(
            job,
            work,
            move |view, (preview, digest), cx| {
                if view.model.receive_release_preview(&asked, preview, digest) {
                    view.preview_release(cx);
                }
            },
            cx,
        );
    }

    fn approve_release(&mut self, cx: &mut Context<Self>) {
        let Some((asked, digest, commands)) = self.model.release.begin_approval() else {
            return;
        };
        let ReleaseAsk { subject, path, tag_name } = asked;
        let work = self.backend.release_approve(subject, path, tag_name, digest, commands);
        let job = RunsJob::pending(
            copy::JOB_RELEASE_RUN.as_str(),
            copy::RELEASE_RUN_FAILED.as_str(),
            element_ids::FLOWS_START_GROUP,
        )
        .failing(|view| view.model.release.finish_load());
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

    fn stop_release(&mut self, put_back: bool, cx: &mut Context<Self>) {
        let Some(request) = self.model.release.begin_stop(put_back) else {
            return;
        };
        let work = self.backend.release_close(request);
        let job = RunsJob::pending(
            copy::JOB_RELEASE_STOP.as_str(),
            copy::RELEASE_STOP_FAILED.as_str(),
            element_ids::FLOWS_START_GROUP,
        )
        .failing(|view| {
            view.model.close_stopped_release();
            view.store_changed = true;
        });
        self.runs_job(
            job,
            work,
            |view, execution, _| {
                view.model.close_stopped_release();
                view.model.apply_execution(execution);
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
