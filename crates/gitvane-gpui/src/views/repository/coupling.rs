use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::Result;
use shared_types::repository_insights::CouplingReport;

use super::RepositoryView;
use crate::copy;
use crate::jobs::track;
use crate::messages::{MessageKey, MessageKind};
use crate::model::coupling_notices;

const COUPLING_MESSAGE_GROUP: &str = "repository-coupling";

impl RepositoryView {
    fn coupling_group(&self) -> String {
        format!("{COUPLING_MESSAGE_GROUP}:{}", self.path.display())
    }

    pub(super) fn refresh_coupling(&mut self, cx: &mut Context<Self>) {
        if self.local_review.is_open() {
            return;
        }
        let paths = self.working.staged_paths();
        self.analyze_coupling(paths, cx);
    }

    pub(super) fn refresh_review_coupling(&mut self, cx: &mut Context<Self>) {
        let paths = self.review_diff.new_paths();
        self.analyze_coupling(paths, cx);
    }

    fn analyze_coupling(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if paths == self.coupling_paths {
            return;
        }
        self.coupling_paths = paths.clone();
        let group = self.coupling_group();
        self.messages.update(cx, |messages, cx| messages.dismiss_group(&group, cx));
        if paths.is_empty() {
            return;
        }
        let reading = self.runtime.coupling(self.path.clone(), paths.clone());
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_ANALYZING_COUPLING, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_coupling(&paths, outcome, cx));
            }
        })
        .detach();
    }

    fn apply_coupling(
        &mut self,
        paths: &[String],
        outcome: Result<CouplingReport>,
        cx: &mut Context<Self>,
    ) {
        if paths != self.coupling_paths.as_slice() {
            return;
        }
        match outcome {
            Ok(report) => {
                let group = self.coupling_group();
                let repository = Some(self.repository_label.clone());
                self.messages.update(cx, |messages, cx| {
                    for notice in coupling_notices(paths, &report) {
                        let key = MessageKey {
                            group: group.clone(),
                            kind: MessageKind::CouplingWarning,
                            code: Some(notice.summary.clone()),
                        };
                        messages.push_keyed_lines_in(
                            key,
                            notice.severity,
                            repository.clone(),
                            notice.summary,
                            &notice.detail,
                            cx,
                        );
                    }
                });
            }
            Err(error) => self.report_operation_error(copy::COUPLING_FAILED, &error, cx),
        }
    }
}
