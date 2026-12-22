use gpui::Context;
use shared_errors::Result;
use shared_types::preview::PreviewApproval;

use super::{RepositoryEvent, RepositoryView};
use crate::copy;
use crate::messages::{MessageKey, MessageKind};
use crate::model::{
    ComparisonAction, PreviewAction, PreviewModel, PreviewSide, RepositorySubview,
    preview_export_result,
};

#[derive(Clone, Copy)]
struct PreviewRun {
    side: PreviewSide,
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
        let run = PreviewRun { side, stopping: action == PreviewAction::Stop };
        let model = self.repository_pull_requests.preview_side_mut(side);
        match action {
            PreviewAction::Open(number) => match model.begin_open(number) {
                Ok(target) => self.finish_preview(
                    run,
                    copy::JOB_OPENING_PREVIEW,
                    copy::PREVIEW_OPEN_FAILED,
                    runtime.preview_open(path, target),
                    PreviewModel::apply_open,
                    cx,
                ),
                Err(summary) => self.refuse(summary, cx),
            },
            PreviewAction::Approve(approval) => {
                if let Some((identity, digest)) = model.begin_approve(approval) {
                    let (job, failure) = match approval {
                        PreviewApproval::Configuration => {
                            (copy::JOB_APPROVING_PREVIEW, copy::PREVIEW_APPROVE_FAILED)
                        }
                        PreviewApproval::Hosts => {
                            (copy::JOB_ALLOWING_PREVIEW_HOSTS, copy::PREVIEW_ALLOW_HOSTS_FAILED)
                        }
                    };
                    self.finish_preview(
                        run,
                        job,
                        failure,
                        runtime.preview_approve(path, identity, digest, approval),
                        PreviewModel::apply_open,
                        cx,
                    );
                }
            }
            PreviewAction::Export => {
                if let Some(proposal) = model.begin_export() {
                    let exported = runtime.preview_export(path, proposal);
                    self.finish_preview(
                        run,
                        copy::JOB_EXPORTING_PREVIEW,
                        copy::PREVIEW_EXPORT_FAILED,
                        async move { preview_export_result(exported.await?) },
                        PreviewModel::apply_export,
                        cx,
                    );
                }
            }
            PreviewAction::Start => {
                if let Some(identity) = model.begin_start() {
                    self.finish_preview(
                        run,
                        copy::JOB_STARTING_PREVIEW,
                        copy::PREVIEW_START_FAILED,
                        runtime.preview_start(path, identity),
                        PreviewModel::apply_session,
                        cx,
                    );
                }
            }
            PreviewAction::Stop => {
                if let Some((identity, generation)) = model.begin_stop() {
                    self.finish_preview(
                        run,
                        copy::JOB_STOPPING_PREVIEW,
                        copy::PREVIEW_STOP_FAILED,
                        runtime.preview_stop(path, identity, generation),
                        PreviewModel::apply_session,
                        cx,
                    );
                }
            }
            PreviewAction::Refresh => {
                if let Some(identity) = model.begin_refresh() {
                    self.finish_preview(
                        run,
                        copy::JOB_REFRESHING_PREVIEW,
                        copy::PREVIEW_REFRESH_FAILED,
                        runtime.preview_session(path, identity),
                        PreviewModel::apply_session,
                        cx,
                    );
                }
            }
            PreviewAction::Close => model.close(),
        }
        self.sync_preview_message(side, cx);
        cx.notify();
    }

    fn refuse(&mut self, summary: &'static str, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| messages.push(summary, None, cx));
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
            .ok_or(copy::REVIEW_PREVIEW_TARGET_MISSING)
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
                    move |view, outcome, cx| {
                        let comparison = view.repository_pull_requests.comparison_mut();
                        if let Err(error) = comparison.apply_changed(sequence, outcome) {
                            view.close_comparison(cx);
                            view.report_operation_error(
                                copy::PREVIEW_COMPARISON_FAILED,
                                &error,
                                cx,
                            );
                        }
                    },
                );
                self.preview_action(PreviewSide::Base, PreviewAction::Open(number), cx);
            }
            Err(summary) => self.refuse(summary, cx),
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
                messages.dismiss_group_except(&group, &[line], cx);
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

    fn finish_preview<T: 'static>(
        &mut self,
        run: PreviewRun,
        job: &'static str,
        failure: &'static str,
        request: impl Future<Output = Result<T>> + 'static,
        apply: fn(&mut PreviewModel, u64, T),
        cx: &mut Context<Self>,
    ) {
        let sequence = self.repository_pull_requests.preview_side(run.side).sequence();
        self.spawn_tracked(job, request, cx, move |view, outcome, cx| {
            let model = view.repository_pull_requests.preview_side_mut(run.side);
            let current = model.is_current(sequence);
            let error = outcome
                .map(|value| apply(model, sequence, value))
                .inspect_err(|_| model.fail(sequence))
                .err();
            if current {
                view.sync_preview_message(run.side, cx);
                if view.repository_pull_requests.preview_side_mut(run.side).take_reveal() {
                    view.show_subview(RepositorySubview::PullRequests, cx);
                    cx.emit(RepositoryEvent::PreviewOpened);
                }
            }
            if let Some(error) = error.filter(|_| current || run.stopping) {
                view.report_operation_error(failure, &error, cx);
            }
            cx.notify();
        });
    }
}
