use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::Result;
use shared_types::preview::PreviewSessionOutcome;
use workspace_runtime::preview::PreviewReview;

use super::RepositoryView;
use crate::copy;
use crate::jobs::track;
use crate::messages::{MessageKey, MessageKind};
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
                    let sequence = model.sequence();
                    let opening = runtime.preview_open(path, target);
                    self.finish_open(
                        sequence,
                        copy::JOB_OPENING_PREVIEW,
                        copy::PREVIEW_OPEN_FAILED,
                        opening,
                        cx,
                    );
                }
            }
            PreviewAction::Approve => {
                if let Some((identity, digest)) = model.begin_approve() {
                    let sequence = model.sequence();
                    let approving = runtime.preview_approve(path, identity, digest);
                    self.finish_open(
                        sequence,
                        copy::JOB_APPROVING_PREVIEW,
                        copy::PREVIEW_APPROVE_FAILED,
                        approving,
                        cx,
                    );
                }
            }
            PreviewAction::Start => {
                if let Some(identity) = model.begin_start() {
                    let sequence = model.sequence();
                    let starting = runtime.preview_start(path, identity);
                    self.finish_session(
                        sequence,
                        copy::JOB_STARTING_PREVIEW,
                        copy::PREVIEW_START_FAILED,
                        starting,
                        cx,
                    );
                }
            }
            PreviewAction::Stop => {
                if let Some((identity, generation)) = model.begin_stop() {
                    let sequence = model.sequence();
                    let stopping = runtime.preview_stop(path, identity, generation);
                    self.finish_session(
                        sequence,
                        copy::JOB_STOPPING_PREVIEW,
                        copy::PREVIEW_STOP_FAILED,
                        stopping,
                        cx,
                    );
                }
            }
            PreviewAction::Refresh => {
                if let Some(identity) = model.begin_refresh() {
                    let sequence = model.sequence();
                    let refreshing = runtime.preview_session(path, identity);
                    self.finish_session(
                        sequence,
                        copy::JOB_REFRESHING_PREVIEW,
                        copy::PREVIEW_REFRESH_FAILED,
                        refreshing,
                        cx,
                    );
                }
            }
            PreviewAction::Close => model.close(),
        }
        self.sync_preview_message(cx);
        cx.notify();
    }

    fn sync_preview_message(&mut self, cx: &mut Context<Self>) {
        let group = format!("{}:{}", copy::PREVIEW_UNAVAILABLE_GROUP, self.path.display());
        let line = self.repository_pull_requests.preview().unavailable_message();
        self.messages.update(cx, |messages, cx| match line {
            Some(line) => {
                messages.dismiss_group_except(&group, line, cx);
                let key = MessageKey {
                    group,
                    kind: MessageKind::PreviewUnavailable,
                    code: Some(line.to_owned()),
                };
                messages.push_keyed(key, line, None, cx);
            }
            None => messages.dismiss_group(&group, cx),
        });
    }

    fn finish_open(
        &mut self,
        sequence: u64,
        job: &'static str,
        failure: &'static str,
        request: RuntimeFuture<PreviewReview>,
        cx: &mut Context<Self>,
    ) {
        self.finish_preview(
            sequence,
            job,
            failure,
            request,
            move |view, opened| {
                view.repository_pull_requests.preview_mut().apply_open(sequence, opened)
            },
            cx,
        );
    }

    fn finish_session(
        &mut self,
        sequence: u64,
        job: &'static str,
        failure: &'static str,
        request: SessionRequest,
        cx: &mut Context<Self>,
    ) {
        self.finish_preview(
            sequence,
            job,
            failure,
            request,
            move |view, session| {
                view.repository_pull_requests.preview_mut().apply_session(sequence, session)
            },
            cx,
        );
    }

    fn finish_preview<T: 'static>(
        &mut self,
        sequence: u64,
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
                        Ok(value) => {
                            apply(view, value);
                            if view.repository_pull_requests.preview().is_current(sequence) {
                                view.sync_preview_message(cx);
                            }
                        }
                        Err(error) => {
                            let current =
                                view.repository_pull_requests.preview().is_current(sequence);
                            view.repository_pull_requests.preview_mut().fail(sequence);
                            if current {
                                view.sync_preview_message(cx);
                                view.report_operation_error(failure, &error, cx);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
