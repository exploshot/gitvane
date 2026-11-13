use std::rc::Rc;

use gitvane_core::dependency_local::{DependencyDetail, DependencyDiffSummary};
use gpui::{App, AsyncApp, Context, Div, WeakEntity};
use shared_errors::Result;

use crate::atoms::ActionHandler;
use crate::copy;
use crate::jobs::track;
use crate::model::DependencyAction;
use crate::organisms::dependency_banner;
use crate::runtime::DependencyDetailRequest;

use super::{RepositoryEvent, RepositoryView};

impl RepositoryView {
    pub(super) fn load_dependencies(&mut self, cx: &mut Context<Self>) {
        let Some(load) = self.dependencies.begin(&self.diff.new_paths()) else {
            return;
        };
        let reading =
            self.runtime.dependency_summary(self.path.clone(), load.head, load.base, load.paths);
        let generation = load.generation;
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_LOADING_DEPENDENCIES, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_dependencies(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn apply_dependencies(
        &mut self,
        generation: u64,
        outcome: Result<DependencyDiffSummary>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(summary) => {
                self.dependencies.apply(generation, summary);
            }
            Err(error) => {
                if self.dependencies.fail(generation) {
                    self.report_operation_error(copy::DEPENDENCY_FAILED, &error, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn dependency_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let selected = self.detail.selected_path()?;
        let view = self.dependencies.view(selected)?;
        let entity = cx.entity();
        let handler: ActionHandler<DependencyAction> =
            Rc::new(move |action: DependencyAction, cx: &mut App| {
                entity.update(cx, |view, cx| view.dependency_action(action, cx))
            });
        Some(dependency_banner(&view, &handler))
    }

    fn dependency_action(&mut self, action: DependencyAction, cx: &mut Context<Self>) {
        match action {
            DependencyAction::ToggleDetail => {
                if self.dependencies.toggle_detail() {
                    self.load_dependency_detail(false, cx);
                }
            }
            DependencyAction::Refresh => self.load_dependency_detail(false, cx),
            DependencyAction::Scan => self.load_dependency_detail(true, cx),
            DependencyAction::SyncCorpus => self.sync_dependency_corpus(cx),
            DependencyAction::OpenSettings => cx.emit(RepositoryEvent::OpenDependencySettings),
        }
        cx.notify();
    }

    fn load_dependency_detail(&mut self, scan: bool, cx: &mut Context<Self>) {
        let Some(manifest) = self.detail.selected_path().map(str::to_owned) else {
            return;
        };
        let Some(load) = self.dependencies.begin_detail() else {
            return;
        };
        let reading = self.runtime.dependency_detail(DependencyDetailRequest {
            path: self.path.clone(),
            head: load.head,
            base: load.base,
            manifest,
            scan,
        });
        let label = if scan {
            copy::JOB_SCANNING_DEPENDENCIES
        } else {
            copy::JOB_LOADING_DEPENDENCY_DETAIL
        };
        let generation = load.generation;
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, label, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_dependency_detail(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn apply_dependency_detail(
        &mut self,
        generation: u64,
        outcome: Result<DependencyDetail>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(detail) => {
                self.dependencies.apply_detail(generation, detail);
            }
            Err(error) => {
                if self.dependencies.fail_detail(generation) {
                    self.report_operation_error(copy::DEPENDENCY_DETAIL_FAILED, &error, cx);
                }
            }
        }
        cx.notify();
    }

    fn sync_dependency_corpus(&mut self, cx: &mut Context<Self>) {
        let syncing = self.runtime.dependency_sync_corpus();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_SYNCING_ADVISORY_CORPUS, syncing, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_corpus_sync(outcome, cx));
            }
        })
        .detach();
    }

    fn apply_corpus_sync(&mut self, outcome: Result<()>, cx: &mut Context<Self>) {
        match outcome {
            Ok(()) => {
                if self.dependencies.detail_open() {
                    self.load_dependency_detail(false, cx);
                }
            }
            Err(error) => self.report_operation_error(copy::DEPENDENCY_SYNC_FAILED, &error, cx),
        }
        cx.notify();
    }
}
