use crate::symbols;
use gpui::{AsyncApp, Context, Stateful, WeakEntity};
use shared_errors::Result;
use shared_types::ChangelogReport;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::{RepositoryState, RepositoryView};
use crate::clipboard::copy_to_clipboard;
use crate::copy;
use crate::jobs::track;
use crate::model::{ReleaseAction, link_references};
use crate::organisms::{ReleaseHandler, release_panel};
use crate::picker::picked_save_path;
use crate::views::bind;

impl RepositoryView {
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
            ReleaseAction::OpenKey(key) => {
                self.release.close();
                self.open_issue_in_list(&key, None, cx);
            }
            ReleaseAction::Copy => {
                if let Some(markdown) = self.release_markdown() {
                    copy_to_clipboard(markdown, copy::COPIED_RELEASE_NOTES.as_str(), cx);
                }
            }
        }
        cx.notify();
    }

    fn release_markdown(&self) -> Option<String> {
        let urls = self.repository_pull_requests.reference_urls();
        self.release.report().map(|report| link_references(&report.markdown, urls.as_ref()))
    }

    fn export_release(&mut self, cx: &mut Context<Self>) {
        let Some(markdown) = self.release_markdown() else {
            return;
        };
        let picked = cx.prompt_for_new_path(&self.path, Some(symbols::RELEASE_EXPORT_FILENAME));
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

    fn build_release(&mut self, cx: &mut Context<Self>) {
        if self.repository_pull_requests.body().is_none()
            && !self.repository_pull_requests.is_loading()
        {
            self.load_repository_pull_requests(false, cx);
        }
        let (generation, from, to) = match self.release.begin_build() {
            Ok(range) => range,
            Err(refusal) => {
                self.refuse_management(refusal.line(), cx);
                return;
            }
        };
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let reading = runtime.read_operation(
            path,
            ReadOperation::Changelog { from_ref: from, to_ref: to },
            ReadResult::into_changelog,
        );
        self.spawn_tracked(
            copy::JOB_BUILDING_RELEASE.as_str(),
            reading,
            cx,
            move |view, outcome, cx| view.apply_release(generation, outcome, cx),
        );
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
        let handler: ReleaseHandler = bind(&cx.entity(), Self::release_action);
        let linking = self.repository_pull_requests.is_loading();
        Some(release_panel(&self.release, linking, &handler))
    }
}
