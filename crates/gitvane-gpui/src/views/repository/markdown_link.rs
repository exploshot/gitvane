use gpui::Context;
use shared_errors::Error;

use super::RepositoryView;
use crate::copy;
use crate::jobs::retry_superseded;
use crate::model::{CardTarget, MarkdownTarget, RepositorySubview, markdown_target};
use crate::molecules::IssueClick;

impl RepositoryView {
    pub(crate) fn open_markdown_link(
        &mut self,
        target: MarkdownTarget,
        url: String,
        cx: &mut Context<Self>,
    ) {
        let MarkdownTarget::Commit(oid) = target else {
            self.open_markdown_target(target, cx);
            return;
        };
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let resolving = retry_superseded(move || runtime.revision_oid(path.clone(), oid.clone()));
        self.spawn_tracked(copy::JOB_REVEALING_COMMIT, resolving, cx, move |view, outcome, cx| {
            match outcome {
                Ok(oid) => view.open_markdown_target(MarkdownTarget::Commit(oid), cx),
                Err(error) => {
                    if !matches!(
                        error,
                        Error::RevisionNotFound { .. }
                            | Error::RevisionAmbiguous { .. }
                            | Error::RevisionNotCommit { .. }
                            | Error::RevisionInvalid { .. }
                    ) {
                        view.report_operation_error(copy::MARKDOWN_LINK_OPEN_FAILED, &error, cx);
                    }
                    crate::views::open_external(
                        Ok(Some(url)),
                        copy::MARKDOWN_LINK_OPEN_FAILED,
                        &view.messages,
                        cx,
                    );
                }
            }
        });
    }

    pub fn markdown_link_target(&self, url: &str) -> Option<MarkdownTarget> {
        if let Some((repository, kind)) = &self.markdown_provider
            && let Some(target) = markdown_target(url, repository, *kind)
        {
            return Some(target);
        }
        self.settings.markdown_link_target(url)
    }

    pub fn open_markdown_target(&mut self, target: MarkdownTarget, cx: &mut Context<Self>) {
        match target {
            MarkdownTarget::Reference(key) => {
                self.open_issue(&key, IssueClick::Navigate, Default::default(), cx)
            }
            MarkdownTarget::PullRequest(number) => self.open_issue(
                "",
                IssueClick::OpenCard(CardTarget::PullRequest(number)),
                Default::default(),
                cx,
            ),
            MarkdownTarget::Commit(oid) => {
                self.show_subview(RepositorySubview::History, cx);
                self.reveal_commit(&oid, cx);
            }
        }
    }
}
