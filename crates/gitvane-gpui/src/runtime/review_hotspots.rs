use std::path::PathBuf;
use std::sync::Arc;

use gitvane_core::review_analysis::{
    admitted_linked_review_repository, resolve_review_repository_record,
};
use gitvane_core::review_hotspots::REVIEW_HOTSPOT_WINDOW_SECONDS;
use shared_types::WorkspaceReview;
use workspace_runtime::file_hotspots::{FileHotspot, FileHotspots};
use workspace_runtime::reads::ReadOperation;

use super::{RepositoryRuntime, RuntimeFuture, run_on};
use crate::pull_requests::now_seconds;

fn hotspot_files(hotspots: FileHotspots) -> Vec<FileHotspot> {
    match hotspots {
        FileHotspots::Available { files, .. } => {
            files.into_iter().filter(|file| file.hotspot).collect()
        }
        FileHotspots::IndexBuilding
        | FileHotspots::SnapshotReplaced
        | FileHotspots::Unavailable { .. } => Vec::new(),
    }
}

impl RepositoryRuntime {
    pub fn review_repository_path(
        &self,
        review: WorkspaceReview,
    ) -> RuntimeFuture<Option<PathBuf>> {
        let providers = self.providers();
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let environment = providers?.environment;
            let store = environment.store();
            let (_, repository, _) =
                resolve_review_repository_record(&review, store, environment.provider()).await?;
            let scope = session.repository_scope();
            Ok(admitted_linked_review_repository(&repository.id, store, &scope)
                .await?
                .map(|(_, admission)| admission.local().to_path_buf()))
        })
    }

    pub fn load_review_hotspots(&self, path: PathBuf) -> RuntimeFuture<Vec<FileHotspot>> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let since = now_seconds()?.saturating_sub(REVIEW_HOTSPOT_WINDOW_SECONDS);
            let read = session.read(path, ReadOperation::CurrentFileHotspots { since }).await;
            match read.and_then(|result| result.into_file_hotspots()) {
                Ok(hotspots) => Ok(hotspot_files(hotspots)),
                Err(error) if error.is_repository_unavailable() => Ok(Vec::new()),
                Err(error) => Err(error),
            }
        })
    }
}
