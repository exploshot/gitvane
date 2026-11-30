use gpui::Context;
use shared_errors::Result;
use shared_types::preview::PreviewSessionOutcome;
use workspace_runtime::preview::PreviewReview;

use super::RepositoryView;
use crate::copy;
use crate::messages::{MessageKey, MessageKind};
use crate::model::{ComparisonAction, PreviewAction, PreviewOpenRefusal, PreviewSide};
use crate::runtime::RuntimeFuture;

type SessionRequest = RuntimeFuture<PreviewSessionOutcome>;

#[derive(Clone, Copy)]
struct PreviewRun {
    side: PreviewSide,
    sequence: u64,
    stopping: bool,
}

impl RepositoryView {
    pub(super) fn preview_action(
        &mut self,
        side: PreviewSide,
        action: PreviewAction,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let model = self.repository_pull_requests.preview_side_mut(side);
        match action {
            PreviewAction::Open(number) => match model.begin_open(number) {
                Ok(target) => {
                    let run = PreviewRun { side, sequence: model.sequence(), stopping: false };
                    let opening = runtime.preview_open(path, target);
                    self.finish_open(
                        run,
                        copy::JOB_OPENING_PREVIEW,
                        copy::PREVIEW_OPEN_FAILED,
                        opening,
                        cx,
                    );
                }
                Err(refusal) => {
                    self.messages
                        .update(cx, |messages, cx| messages.push(refusal.summary(), None, cx));
                }
            },
            PreviewAction::Approve => {
                if let Some((identity, digest)) = model.begin_approve() {
                    let run = PreviewRun { side, sequence: model.sequence(), stopping: false };
                    let approving = runtime.preview_approve(path, identity, digest);
                    self.finish_open(
                        run,
                        copy::JOB_APPROVING_PREVIEW,
                        copy::PREVIEW_APPROVE_FAILED,
                        approving,
                        cx,
                    );
                }
            }
            PreviewAction::Start => {
                if let Some(identity) = model.begin_start() {
                    let run = PreviewRun { side, sequence: model.sequence(), stopping: false };
                    let starting = runtime.preview_start(path, identity);
                    self.finish_session(
                        run,
                        copy::JOB_STARTING_PREVIEW,
                        copy::PREVIEW_START_FAILED,
                        starting,
                        cx,
                    );
                }
            }
            PreviewAction::Stop => {
                if let Some((identity, generation)) = model.begin_stop() {
                    let run = PreviewRun { side, sequence: model.sequence(), stopping: true };
                    let stopping = runtime.preview_stop(path, identity, generation);
                    self.finish_session(
                        run,
                        copy::JOB_STOPPING_PREVIEW,
                        copy::PREVIEW_STOP_FAILED,
                        stopping,
                        cx,
                    );
                }
            }
            PreviewAction::Refresh => {
                if let Some(identity) = model.begin_refresh() {
                    let run = PreviewRun { side, sequence: model.sequence(), stopping: false };
                    let refreshing = runtime.preview_session(path, identity);
                    self.finish_session(
                        run,
                        copy::JOB_REFRESHING_PREVIEW,
                        copy::PREVIEW_REFRESH_FAILED,
                        refreshing,
                        cx,
                    );
                }
            }
            PreviewAction::Close => model.close(),
        }
        self.sync_preview_message(side, cx);
        cx.notify();
    }

    pub(super) fn comparison_action(&mut self, action: ComparisonAction, cx: &mut Context<Self>) {
        match action {
            ComparisonAction::Pin(number) => self.pin_comparison(number, cx),
            ComparisonAction::Close => self.close_comparison(cx),
        }
        cx.notify();
    }

    fn close_comparison(&mut self, cx: &mut Context<Self>) {
        self.preview_action(PreviewSide::Base, PreviewAction::Stop, cx);
        self.repository_pull_requests.comparison_mut().close();
        self.sync_preview_message(PreviewSide::Base, cx);
    }

    fn pin_comparison(&mut self, number: u64, cx: &mut Context<Self>) {
        self.preview_action(PreviewSide::Base, PreviewAction::Stop, cx);
        let pinned = self
            .repository_pull_requests
            .preview_side(PreviewSide::Head)
            .target(number)
            .cloned()
            .ok_or(PreviewOpenRefusal::Missing)
            .and_then(|head| {
                self.repository_pull_requests.comparison_mut().begin_pair(number, &head)
            });
        match pinned {
            Ok((base, head, sequence)) => {
                let loading = self.runtime.commit_files(self.path.clone(), head, vec![base]);
                self.spawn_tracked(
                    copy::JOB_LOADING_PREVIEW_COMPARISON,
                    loading,
                    cx,
                    move |view, outcome, cx| match outcome {
                        Ok(files) => view
                            .repository_pull_requests
                            .comparison_mut()
                            .apply_changed(sequence, &files),
                        Err(error) => {
                            if view.repository_pull_requests.comparison_mut().is_current(sequence) {
                                view.close_comparison(cx);
                                view.report_operation_error(
                                    copy::PREVIEW_COMPARISON_FAILED,
                                    &error,
                                    cx,
                                );
                            }
                        }
                    },
                );
                self.preview_action(PreviewSide::Base, PreviewAction::Open(number), cx);
            }
            Err(refusal) => {
                self.messages.update(cx, |messages, cx| messages.push(refusal.summary(), None, cx));
            }
        }
    }

    fn sync_preview_message(&mut self, side: PreviewSide, cx: &mut Context<Self>) {
        let group = self.notice_group(match side {
            PreviewSide::Head => copy::PREVIEW_UNAVAILABLE_GROUP,
            PreviewSide::Base => copy::PREVIEW_BASE_UNAVAILABLE_GROUP,
        });
        let line = self.repository_pull_requests.preview_side(side).unavailable_message();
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
        run: PreviewRun,
        job: &'static str,
        failure: &'static str,
        request: RuntimeFuture<PreviewReview>,
        cx: &mut Context<Self>,
    ) {
        self.finish_preview(
            run,
            job,
            failure,
            request,
            move |view, opened| {
                view.repository_pull_requests
                    .preview_side_mut(run.side)
                    .apply_open(run.sequence, opened)
            },
            cx,
        );
    }

    fn finish_session(
        &mut self,
        run: PreviewRun,
        job: &'static str,
        failure: &'static str,
        request: SessionRequest,
        cx: &mut Context<Self>,
    ) {
        self.finish_preview(
            run,
            job,
            failure,
            request,
            move |view, session| {
                view.repository_pull_requests
                    .preview_side_mut(run.side)
                    .apply_session(run.sequence, session)
            },
            cx,
        );
    }

    fn finish_preview<T: 'static>(
        &mut self,
        run: PreviewRun,
        job: &'static str,
        failure: &'static str,
        request: impl Future<Output = Result<T>> + 'static,
        apply: impl FnOnce(&mut Self, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.spawn_tracked(job, request, cx, move |view, outcome, cx| {
            match outcome {
                Ok(value) => {
                    apply(view, value);
                    if view.repository_pull_requests.preview_side(run.side).is_current(run.sequence)
                    {
                        view.sync_preview_message(run.side, cx);
                    }
                }
                Err(error) => {
                    let model = view.repository_pull_requests.preview_side_mut(run.side);
                    let current = model.is_current(run.sequence);
                    model.fail(run.sequence);
                    if current {
                        view.sync_preview_message(run.side, cx);
                    }
                    if current || run.stopping {
                        view.report_operation_error(failure, &error, cx);
                    }
                }
            }
            cx.notify();
        });
    }
}
