use tokio::sync::mpsc::UnboundedSender;

use super::*;
use crate::model::{PaletteCommit, PaletteRepository};
use crate::runtime::index_ready::IndexRead;

impl RepositoryView {
    pub fn palette_repository(&self) -> Option<PaletteRepository> {
        self.repository_data().map(|data| PaletteRepository {
            remote: !data.remotes.is_empty(),
            branch: data.current_branch().is_some(),
        })
    }

    pub fn palette_commit_search(
        &self,
        term: String,
        updates: UnboundedSender<Vec<PaletteCommit>>,
    ) -> Option<IndexRead<Vec<PaletteCommit>>> {
        self.repository_data()?;
        let filter = self.graph.seed_filter();
        Some(self.runtime.palette_commits(self.path.clone(), term, filter, updates))
    }

    fn palette_revision(&self) -> Option<String> {
        self.repository_data().and_then(|data| data.head_oid(&self.path))
    }

    pub fn palette_file_listing(&self) -> Option<RuntimeFuture<Vec<String>>> {
        let revision = self.palette_revision()?;
        Some(self.runtime.palette_files(self.path.clone(), revision))
    }

    pub fn open_palette_file(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some(revision) = self.palette_revision() {
            self.open_revision_file_at_line(revision, path, None, cx);
            cx.notify();
        }
    }

    pub fn open_palette_commit(&mut self, sha: &str, cx: &mut Context<Self>) {
        self.reveal_commit(sha, cx);
        cx.notify();
    }
}
