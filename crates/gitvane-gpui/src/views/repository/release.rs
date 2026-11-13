use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, AsyncApp, ClipboardItem, Context, Stateful, WeakEntity};
use shared_errors::Result;
use shared_types::ChangelogReport;

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::jobs::{retry_superseded, track};
use crate::model::{ReleaseAction, release_tags};
use crate::organisms::{ReleaseHandler, release_panel};

impl RepositoryView {
    fn release_tag_names(&self) -> Vec<String> {
        match &self.state {
            RepositoryState::Ready(data) => {
                data.tags.listed().map_or_else(Vec::new, |tags| release_tags(tags))
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn open_release(&mut self) {
        let tags = self.release_tag_names();
        self.close_panels();
        self.release.open(&tags);
    }

    pub(super) fn release_action(&mut self, action: ReleaseAction, cx: &mut Context<Self>) {
        match action {
            ReleaseAction::Close => self.release.close(),
            ReleaseAction::Pick(end, index) => {
                if let Some(tag) = self.release_tag_names().get(index) {
                    self.release.pick(end, tag);
                }
            }
            ReleaseAction::Build => self.build_release(cx),
            ReleaseAction::Copy => {
                if let Some(report) = self.release.report() {
                    cx.write_to_clipboard(ClipboardItem::new_string(report.markdown.clone()));
                    self.announce(copy::RELEASE_COPIED, cx);
                }
            }
        }
        cx.notify();
    }

    fn build_release(&mut self, cx: &mut Context<Self>) {
        let tags = self.release_tag_names();
        let (generation, from, to) = match self.release.begin_build(&tags) {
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
        Some(release_panel(&self.release, &self.release_tag_names(), &handler))
    }
}
