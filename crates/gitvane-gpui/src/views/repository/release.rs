use std::rc::Rc;

use gpui::{App, AsyncApp, ClipboardItem, Context, Stateful, WeakEntity};
use shared_errors::Result;
use shared_types::ChangelogReport;

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::jobs::{retry_superseded, track};
use crate::model::ReleaseAction;
use crate::organisms::{ReleaseHandler, release_panel};
use crate::picker::picked_save_path;

impl RepositoryView {
    pub(super) fn open_release(&mut self) {
        self.close_panels();
        self.release.open();
    }

    pub(super) fn release_action(&mut self, action: ReleaseAction, cx: &mut Context<Self>) {
        match action {
            ReleaseAction::Close => self.release.close(),
            ReleaseAction::Pick(end, tag) => {
                if let Err(refusal) = self.release.pick(end, tag) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            ReleaseAction::Build => self.build_release(cx),
            ReleaseAction::Export => self.export_release(cx),
            ReleaseAction::OpenKey(key) => self.open_release_key(key, cx),
            ReleaseAction::Copy => {
                if let Some(report) = self.release.report() {
                    cx.write_to_clipboard(ClipboardItem::new_string(report.markdown.clone()));
                    self.announce(copy::RELEASE_COPIED, cx);
                }
            }
        }
        cx.notify();
    }

    fn export_release(&mut self, cx: &mut Context<Self>) {
        let Some(report) = self.release.report() else {
            return;
        };
        let markdown = report.markdown.clone();
        let picked = cx.prompt_for_new_path(&self.path, Some(copy::RELEASE_EXPORT_FILENAME));
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Some(destination) = picked_save_path(picked, &messages, cx).await else {
                return;
            };
            let writing = runtime.export_text(destination, markdown);
            let outcome = track(&jobs, &messages, copy::JOB_EXPORTING_RELEASE, writing, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| match outcome {
                    Ok(()) => view.announce(copy::RELEASE_EXPORTED, cx),
                    Err(error) => {
                        view.report_operation_error(copy::RELEASE_EXPORT_FAILED, &error, cx)
                    }
                });
            }
        })
        .detach();
    }

    fn open_release_key(&mut self, key: String, cx: &mut Context<Self>) {
        let opening = self.runtime.open_issue_key(self.path.clone(), key);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_OPENING_TICKET, opening, cx).await;
            if let (Err(error), Some(view)) = (outcome, this.upgrade()) {
                view.update(cx, |view, cx| {
                    view.report_operation_error(copy::RELEASE_OPEN_KEY_FAILED, &error, cx)
                });
            }
        })
        .detach();
    }

    fn build_release(&mut self, cx: &mut Context<Self>) {
        let (generation, from, to) = match self.release.begin_build() {
            Ok(range) => range,
            Err(refusal) => {
                self.refuse_management(refusal.line(), cx);
                return;
            }
        };
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let reading =
            retry_superseded(move || runtime.changelog(path.clone(), from.clone(), to.clone()));
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_BUILDING_RELEASE, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_release(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn apply_release(
        &mut self,
        generation: u64,
        outcome: Result<ChangelogReport>,
        cx: &mut Context<Self>,
    ) {
        if !self.release.settle(generation) {
            return;
        }
        match outcome {
            Ok(report) => {
                if let Err(refusal) = self.release.accept(report) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            Err(error) => self.report_operation_error(copy::RELEASE_FAILED, &error, cx),
        }
        cx.notify();
    }

    pub(super) fn release_panel(&self, cx: &mut Context<Self>) -> Option<Stateful<gpui::Div>> {
        if !self.release.is_open() || !matches!(self.state, RepositoryState::Ready(_)) {
            return None;
        }
        let entity = cx.entity();
        let handler: ReleaseHandler = Rc::new(move |action: ReleaseAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.release_action(action, cx))
        });
        Some(release_panel(&self.release, &handler))
    }
}
