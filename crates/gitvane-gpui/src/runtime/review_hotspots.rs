use gitvane_core::remote_stacks::{PullRequestStack, review_stacks};
use gitvane_core::review_comparison::prepare_review_comparison;
use std::path::PathBuf;

use gitvane_core::review_analysis::{
    admitted_linked_review_repository, resolve_review_repository_record,
};
use gitvane_core::review_hotspots::REVIEW_HOTSPOT_WINDOW_SECONDS;
use shared_errors::Error;
use shared_types::WorkspaceReview;
use workspace_runtime::file_hotspots::{FileHotspot, FileHotspots};
use workspace_runtime::reads::ReadOperation;

use super::{RepositoryRuntime, RuntimeFuture, is_remote_path};
use crate::model::RepositoryKind;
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

pub struct LinkedRepository {
    pub path: PathBuf,
    pub common: PathBuf,
    pub kind: RepositoryKind,
}

impl RepositoryRuntime {
    pub fn review_stacks(&self, review: WorkspaceReview) -> RuntimeFuture<Vec<PullRequestStack>> {
        let providers = self.providers();
        self.on_session(move |_| async move {
            let environment = providers?.environment;
            review_stacks(&review, environment.store(), environment.provider()).await
        })
    }

    pub fn review_repository_path(
        &self,
        review: WorkspaceReview,
    ) -> RuntimeFuture<Option<LinkedRepository>> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let environment = providers?.environment;
            let store = environment.store();
            let (_, repository, _) =
                resolve_review_repository_record(&review, store, environment.provider()).await?;
            let scope = session.repository_scope();
            let linked = admitted_linked_review_repository(&repository.id, store, &scope).await?;
            let Some((_, admission)) = linked else {
                return Ok(None);
            };
            let kind = match admission.require_without_jujutsu() {
                Ok(()) => RepositoryKind::Git,
                Err(Error::JujutsuRepository) => RepositoryKind::Jujutsu,
                Err(error) => return Err(error),
            };
            Ok(Some(LinkedRepository {
                path: admission.local().to_path_buf(),
                common: admission.common().to_path_buf(),
                kind,
            }))
        })
    }

    pub fn review_comparison(
        &self,
        review: WorkspaceReview,
        base_oid: String,
        head_oid: String,
    ) -> RuntimeFuture<String> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let environment = providers?.environment;
            prepare_review_comparison(
                &review,
                base_oid,
                head_oid,
                environment.store(),
                environment.provider(),
                session.repository_scope(),
            )
            .await
        })
    }

    pub fn review_preview_tab(
        &self,
        common: PathBuf,
        tabs: Vec<PathBuf>,
    ) -> RuntimeFuture<Option<PathBuf>> {
        self.on_session(move |session| async move {
            let scope = session.repository_scope();
            let mut failure = None;
            for tab in tabs.into_iter().filter(|tab| !is_remote_path(tab)) {
                match scope.admit(&tab) {
                    Ok(admission) if admission.common() == common => return Ok(Some(tab)),
                    Ok(_) | Err(Error::RepositoryNotInSession { .. }) => {}
                    Err(error)
                        if error.is_repository_unavailable() && !common.starts_with(&tab) => {}
                    Err(error) => {
                        failure.get_or_insert(error);
                    }
                }
            }
            failure.map_or(Ok(None), Err)
        })
    }

    pub fn load_review_hotspots(&self, path: PathBuf) -> RuntimeFuture<Vec<FileHotspot>> {
        self.on_session(move |session| async move {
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
