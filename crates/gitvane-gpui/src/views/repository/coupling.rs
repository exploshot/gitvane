use gpui::Context;
use shared_errors::Result;
use shared_types::repository_insights::CouplingReport;

use super::RepositoryView;
use super::tracked::LoadKind;
use crate::copy;
use crate::messages::MessageKind;
use crate::model::coupling_notices;

pub(super) const COUPLING_MESSAGE_GROUP: &str = "repository-coupling";

impl RepositoryView {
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
        if self.kind().history_only() || paths == self.coupling_paths {
            return;
        }
        self.coupling_paths = paths.clone();
        self.sync_notices(COUPLING_MESSAGE_GROUP, MessageKind::CouplingWarning, &[], cx);
        if paths.is_empty() {
            return;
        }
        let reading = self.runtime.coupling(self.path.clone(), paths.clone());
        self.spawn_single_flight(
            LoadKind::Coupling,
            copy::JOB_ANALYZING_COUPLING,
            reading,
            cx,
            move |view, outcome, cx| view.apply_coupling(&paths, outcome, cx),
        );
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
            Ok(report) => self.sync_notices(
                COUPLING_MESSAGE_GROUP,
                MessageKind::CouplingWarning,
                &coupling_notices(paths, &report),
                cx,
            ),
            Err(error) => self.report_operation_error(copy::COUPLING_FAILED, &error, cx),
        }
    }
}
