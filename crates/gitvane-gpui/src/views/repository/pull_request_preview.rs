use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::Result;
use shared_types::preview::PreviewSessionOutcome;
use workspace_runtime::preview::PreviewReview;

use super::RepositoryView;
use crate::copy;
use crate::jobs::track;
use crate::model::PreviewAction;
use crate::runtime::RuntimeFuture;

type SessionRequest = RuntimeFuture<PreviewSessionOutcome>;

impl RepositoryView {
    pub(super) fn preview_action(&mut self, action: PreviewAction, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let model = self.repository_pull_requests.preview_mut();
        match action {
            PreviewAction::Open(number) => {
                if let Some(target) = model.begin_open(number) {
                    let opening = runtime.preview_open(path, target);
                    self.finish_open(
                        number,
                        copy::JOB_OPENING_PREVIEW,
                        copy::PREVIEW_OPEN_FAILED,
                        opening,
                        cx,
                    );
                }
            }
            PreviewAction::Approve => {
                if let Some((number, identity, digest)) = model.begin_approve() {
                    let approving = runtime.preview_approve(path, identity, digest);
                    self.finish_open(
                        number,
                        copy::JOB_APPROVING_PREVIEW,
                        copy::PREVIEW_APPROVE_FAILED,
                        approving,
                        cx,
                    );
                }
            }
            PreviewAction::Start => {
                if let Some((number, identity)) = model.begin_start() {
                    let starting = runtime.preview_start(path, identity);
                    self.finish_session(
                        number,
                        copy::JOB_STARTING_PREVIEW,
                        copy::PREVIEW_START_FAILED,
                        starting,
                        cx,
                    );
                }
            }
            PreviewAction::Stop => {
                if let Some((number, identity, generation)) = model.begin_stop() {
                    let stopping = runtime.preview_stop(identity, generation);
                    self.finish_session(
                        number,
                        copy::JOB_STOPPING_PREVIEW,
                        copy::PREVIEW_STOP_FAILED,
                        stopping,
                        cx,
                    );
                }
            }
            PreviewAction::Refresh => {
                if let Some((number, identity)) = model.begin_refresh() {
                    let refreshing = runtime.preview_session(identity);
                    self.finish_session(
                        number,
                        copy::JOB_REFRESHING_PREVIEW,
                        copy::PREVIEW_REFRESH_FAILED,
                        refreshing,
                        cx,
                    );
                }
            }
            PreviewAction::Close => model.close(),
        }
        cx.notify();
    }

    fn finish_open(
        &mut self,
        number: u64,
        job: &'static str,
        failure: &'static str,
        request: RuntimeFuture<PreviewReview>,
        cx: &mut Context<Self>,
    ) {
        self.finish_preview(
            number,
            job,
            failure,
            request,
            move |view, opened| {
                view.repository_pull_requests.preview_mut().apply_open(number, opened)
            },
            cx,
        );
    }

    fn finish_session(
        &mut self,
        number: u64,
        job: &'static str,
        failure: &'static str,
        request: SessionRequest,
        cx: &mut Context<Self>,
    ) {
        self.finish_preview(
            number,
            job,
            failure,
            request,
            move |view, session| {
                view.repository_pull_requests.preview_mut().apply_session(number, session)
            },
            cx,
        );
    }

    fn finish_preview<T: 'static>(
        &mut self,
        number: u64,
        job: &'static str,
        failure: &'static str,
        request: impl Future<Output = Result<T>> + 'static,
        apply: impl FnOnce(&mut Self, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, job, request, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(value) => apply(view, value),
                        Err(error) => {
                            view.repository_pull_requests.preview_mut().fail(number);
                            view.report_operation_error(failure, &error, cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
