use tokio::sync::mpsc::UnboundedSender;

use super::*;
use crate::model::{PaletteEntry, PaletteRepository};
use crate::runtime::index_ready::IndexRead;

impl RepositoryView {
    pub fn palette_repository(&self) -> Option<PaletteRepository> {
        match &self.state {
            RepositoryState::Loading => Some(PaletteRepository::Loading),
            RepositoryState::Ready(_) if self.kind().history_only() => None,
            RepositoryState::Ready(data) => Some(PaletteRepository::Ready {
                remote: !data.remotes.is_empty(),
                branch: data.current_branch().is_some(),
                offered: self.offered_operations(),
                kind: self.kind(),
            }),
            RepositoryState::Remote
            | RepositoryState::Unavailable(_)
            | RepositoryState::Failed(_) => None,
        }
    }

    pub fn palette_data_revision(&self) -> u64 {
        self.data_revision
    }

    pub fn palette_commit_search(
        &self,
        term: String,
        updates: UnboundedSender<Vec<PaletteEntry>>,
    ) -> Option<IndexRead<Vec<PaletteEntry>>> {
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
        self.show_subview(RepositorySubview::History, cx);
        self.reveal_commit(sha, cx);
        cx.notify();
    }
}
