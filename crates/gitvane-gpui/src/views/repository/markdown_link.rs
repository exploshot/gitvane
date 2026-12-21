use gpui::Context;
use shared_errors::Error;
use workspace_runtime::history_reveal::RevealOutcome;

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
        let prefix = oid.to_ascii_lowercase();
        let pinned_sha = self.graph.pinned_sha().map(str::to_owned);
        let seed_filter = self.graph.seed_filter();
        let resolving = retry_superseded(move || {
            runtime.reveal_commit(
                path.clone(),
                oid.clone(),
                None,
                pinned_sha.clone(),
                seed_filter.clone(),
            )
        });
        self.spawn_tracked(copy::JOB_REVEALING_COMMIT, resolving, cx, move |view, outcome, cx| {
            match outcome {
                Ok((oid, reveal @ RevealOutcome::Window(_))) if oid.starts_with(&prefix) => {
                    view.show_subview(RepositorySubview::History, cx);
                    view.supersede_reveal();
                    view.reveal_retries = 0;
                    view.open_diff(cx);
                    view.apply_reveal(view.reveal_generation, &oid, Ok((oid.clone(), reveal)), cx);
                    return;
                }
                Ok(_) => {}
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
                }
            }
            crate::views::open_external(
                Ok(Some(url)),
                copy::MARKDOWN_LINK_OPEN_FAILED,
                &view.messages,
                None,
                cx,
            );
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
