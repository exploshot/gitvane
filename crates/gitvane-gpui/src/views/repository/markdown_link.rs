use gpui::Context;

use super::RepositoryView;
use crate::model::{MarkdownTarget, RepositorySubview, markdown_target};
use crate::molecules::IssueClick;

impl RepositoryView {
    pub fn markdown_link_target(&self, url: &str) -> Option<MarkdownTarget> {
        if let Some((repository, kind)) = &self.markdown_provider
            && let Some(target) = markdown_target(url, repository, *kind)
        {
            return Some(target);
        }
        self.issues.markdown_link_target(url)
    }

    pub fn open_markdown_target(&mut self, target: MarkdownTarget, cx: &mut Context<Self>) {
        match target {
            MarkdownTarget::Reference(key) => {
                self.open_issue(&key, IssueClick::Navigate, Default::default(), cx)
            }
            MarkdownTarget::Commit(oid) => {
                self.show_subview(RepositorySubview::History, cx);
                self.reveal_commit(&oid, cx);
            }
        }
    }
}
