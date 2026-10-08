use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use shared_errors::{Error, Result};
use shared_types::RepositoryIdentity;
use shared_types::preview::{
    PreviewFailure, PreviewIdentity, PreviewLocalAuthorization, PreviewPhase, PreviewProposal,
    PreviewProposalLayer, PreviewSession, PreviewSessionOutcome, PreviewSettings,
    PreviewStartAuthorization, PreviewStartOutcome, PreviewStopReason, PreviewUnavailable,
    StartPreviewRequest, resolve_preview_proposal,
};
use shared_types::repository_configuration::ResolutionContext;
use store::{LocalDirectoryPath, RecordId, SqlStore};

const INVALID_REQUEST: &str = "invalid preview request";
const PREVIEW_STATE_POISONED: &str = "preview state is unavailable";
const PREVIEW_PROJECT_ROOT_UNAVAILABLE: &str = "preview project root is unavailable";

fn invalid() -> Error {
    Error::Validation { reason: INVALID_REQUEST.to_owned() }
}

fn state_error() -> Error {
    Error::Ipc { detail: PREVIEW_STATE_POISONED.to_owned() }
}

pub fn prepare_preview_workspace(
    authorization: &PreviewStartAuthorization,
    repository_path: &str,
    proposal: &PreviewProposal,
) -> Result<git_engine::PreviewSnapshot> {
    prepare_preview_workspace_recorded(authorization, repository_path, proposal, |_| Ok(()))
}

pub fn prepare_preview_workspace_recorded(
    authorization: &PreviewStartAuthorization,
    repository_path: &str,
    proposal: &PreviewProposal,
    record: impl FnOnce(&Path) -> Result<()>,
) -> Result<git_engine::PreviewSnapshot> {
    proposal.validate().map_err(|_| invalid())?;
    let workspace = git_engine::materialize_preview_revision_with_record(
        repository_path,
        &authorization.identity().revision,
        record,
    )?;
    let root = if proposal.project_root == "." {
        match std::fs::symlink_metadata(workspace.path()) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
            Ok(_) | Err(_) => {
                Err(Error::Validation { reason: PREVIEW_PROJECT_ROOT_UNAVAILABLE.to_owned() })
            }
        }
    } else {
        shared_types::repository_configuration::open_repository_directory(
            workspace.path(),
            &proposal.project_root,
        )
        .map(|_| ())
        .map_err(|_| Error::Validation { reason: PREVIEW_PROJECT_ROOT_UNAVAILABLE.to_owned() })
    };
    if let Err(primary) = root {
        return match workspace.remove() {
            Ok(()) => Err(primary),
            Err(cleanup) => Err(Error::LocalCheckCleanupFailed {
                check: Box::new(primary),
                cleanup: Box::new(cleanup),
            }),
        };
    }
    Ok(workspace)
}

pub struct PreviewService {
    store: Arc<SqlStore>,
    live: Mutex<BTreeMap<PreviewIdentity, PreviewWorkspace>>,
    recovery_unavailable: Option<PreviewUnavailable>,
}

enum PreviewWorkspace {
    Preparing { cancelled: bool },
    Live(git_engine::PreviewSnapshot),
}

impl PreviewService {
    fn recover(store: &SqlStore) -> std::result::Result<(), PreviewUnavailable> {
        let workspaces =
            store.list_preview_recovery_workspaces().map_err(|_| PreviewUnavailable::Storage)?;
        for workspace in workspaces {
            git_engine::recover_local_check_worktree(
                Path::new(&workspace.common_path),
                &workspace.name,
                Path::new(&workspace.path),
            )
            .map_err(|_| PreviewUnavailable::Workspace)?;
            store
                .complete_preview_recovery(workspace.identity, workspace.generation)
                .map_err(|_| PreviewUnavailable::Storage)?;
        }
        let snapshots =
            store.list_preview_recovery_snapshots().map_err(|_| PreviewUnavailable::Storage)?;
        for snapshot in snapshots {
            git_engine::recover_preview_snapshot(Path::new(&snapshot.path))
                .map_err(|_| PreviewUnavailable::Workspace)?;
            store
                .complete_preview_snapshot_recovery(snapshot.identity, snapshot.generation)
                .map_err(|_| PreviewUnavailable::Storage)?;
        }
        store.recover_preview_sessions().map_err(|_| PreviewUnavailable::Storage)?;
        Ok(())
    }

    fn register_preparing(
        live: &mut BTreeMap<PreviewIdentity, PreviewWorkspace>,
        session: &PreviewSession,
    ) -> Result<()> {
        if live.contains_key(&session.identity) {
            return Err(invalid());
        }
        live.insert(session.identity.clone(), PreviewWorkspace::Preparing { cancelled: false });
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn register_preparing_for_test(&self, session: &PreviewSession) -> Result<()> {
        let mut live = self.live.lock().map_err(|_| state_error())?;
        Self::register_preparing(&mut live, session)
    }

    #[cfg(feature = "test-support")]
    pub fn finish_preparing_for_test(
        &self,
        session: PreviewSession,
        workspace: git_engine::PreviewSnapshot,
    ) -> Result<()> {
        self.discard_preparation(session, workspace, PreviewStopReason::Cancelled)
    }

    #[cfg(feature = "test-support")]
    pub fn fail_preparing_for_test(
        &self,
        session: &PreviewSession,
        cleanup_error: bool,
    ) -> Result<()> {
        self.fail_preparation(session, cleanup_error)
    }

    fn fail_preparation(&self, session: &PreviewSession, cleanup_error: bool) -> Result<()> {
        let recovery_failed = match self.store.list_preview_recovery_snapshots() {
            Ok(snapshots) => snapshots
                .into_iter()
                .find(|snapshot| {
                    snapshot.identity == session.identity
                        && snapshot.generation == session.generation
                })
                .is_some_and(|snapshot| {
                    git_engine::recover_preview_snapshot(Path::new(&snapshot.path))
                        .and_then(|()| {
                            self.store
                                .clear_preview_snapshot(snapshot.identity, snapshot.generation)
                        })
                        .is_err()
                }),
            Err(_) => true,
        };
        let cleanup_error = cleanup_error || recovery_failed;
        let mut live = self.live.lock().map_err(|_| state_error())?;
        let cancelled = match live.remove(&session.identity).ok_or_else(state_error)? {
            PreviewWorkspace::Preparing { cancelled } => cancelled,
            PreviewWorkspace::Live(_) => return Err(state_error()),
        };
        if cancelled && !cleanup_error {
            self.store.advance_preview_session(
                session.identity.clone(),
                session.generation,
                PreviewPhase::Stopped,
                None,
                Some(PreviewStopReason::Cancelled),
                false,
            )?;
        } else {
            self.store.advance_preview_session(
                session.identity.clone(),
                session.generation,
                PreviewPhase::Failed,
                Some(PreviewFailure::Workspace),
                None,
                cleanup_error,
            )?;
        }
        Ok(())
    }

    fn discard_preparation(
        &self,
        session: PreviewSession,
        workspace: git_engine::PreviewSnapshot,
        reason: PreviewStopReason,
    ) -> Result<()> {
        let mut live = self.live.lock().map_err(|_| state_error())?;
        let cancelled = match live.remove(&session.identity).ok_or_else(state_error)? {
            PreviewWorkspace::Preparing { cancelled } => cancelled,
            PreviewWorkspace::Live(_) => return Err(state_error()),
        };
        let reason = if cancelled { PreviewStopReason::Cancelled } else { reason };
        let transition = if cancelled {
            Ok(())
        } else {
            self.store
                .advance_preview_session(
                    session.identity.clone(),
                    session.generation,
                    PreviewPhase::Stopping,
                    None,
                    Some(reason),
                    false,
                )
                .map(|_| ())
        };
        let cleanup = workspace.remove();
        transition?;
        match cleanup {
            Ok(()) => {
                self.store.clear_preview_snapshot(session.identity.clone(), session.generation)?;
                self.store.advance_preview_session(
                    session.identity,
                    session.generation,
                    PreviewPhase::Stopped,
                    None,
                    Some(reason),
                    false,
                )?;
            }
            Err(_) => {
                self.store.advance_preview_session(
                    session.identity,
                    session.generation,
                    PreviewPhase::Failed,
                    Some(PreviewFailure::Cleanup),
                    Some(PreviewStopReason::CleanupFailed),
                    true,
                )?;
            }
        }
        Ok(())
    }

    pub fn new(store: Arc<SqlStore>) -> Self {
        let recovery_unavailable = Self::recover(&store).err();
        Self { store, live: Mutex::new(BTreeMap::new()), recovery_unavailable }
    }

    pub fn save_proposals(
        &self,
        identity: PreviewIdentity,
        layers: Vec<PreviewProposalLayer>,
        context: ResolutionContext,
    ) -> Result<()> {
        identity.validate().map_err(|_| invalid())?;
        let proposal = resolve_preview_proposal(&layers, &context)
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
        self.store.put_preview_layers(identity, layers, proposal)
    }

    pub fn authorize(
        &self,
        identity: PreviewIdentity,
        authorization: PreviewLocalAuthorization,
    ) -> Result<()> {
        self.store.set_preview_authorization(identity, authorization)
    }

    pub fn settings(&self, identity: PreviewIdentity) -> Result<Option<PreviewSettings>> {
        self.store.get_preview_settings(identity)
    }

    pub fn session(&self, identity: PreviewIdentity) -> Result<PreviewSessionOutcome> {
        if let Some(reason) = self.recovery_unavailable {
            return Ok(PreviewSessionOutcome::Unavailable(reason));
        }
        let session = match self.store.get_preview_session(identity.clone()) {
            Ok(Some(session)) => session,
            Ok(None) => {
                return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session));
            }
            Err(_) => return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        let live = match self.live.lock() {
            Ok(live) => live,
            Err(_) => return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        if live.contains_key(&identity) {
            Ok(PreviewSessionOutcome::Session(session))
        } else if session.cleanup_error {
            Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace))
        } else {
            Ok(PreviewSessionOutcome::Session(session))
        }
    }

    async fn check_source(
        &self,
        request: &StartPreviewRequest,
    ) -> std::result::Result<ResolutionContext, PreviewUnavailable> {
        let common = match git_engine::repository_identity(&request.repository_path) {
            Ok(common) => common,
            Err(_) => return Err(PreviewUnavailable::Repository),
        };
        let (worktree_path, branch_name) =
            git_engine::preview_source_context(&request.repository_path)
                .map_err(|_| PreviewUnavailable::Repository)?;
        let worktree_identity = RepositoryIdentity::from_directory(&worktree_path)
            .map_err(|_| PreviewUnavailable::Repository)?;
        let actual = match RepositoryIdentity::from_directory(&common) {
            Ok(identity) => identity,
            Err(_) => return Err(PreviewUnavailable::Repository),
        };
        if actual.as_str() != request.identity.repository_identity {
            return Err(PreviewUnavailable::Repository);
        }
        let Some(common_text) = common.to_str() else {
            return Err(PreviewUnavailable::Repository);
        };
        let local_path = match LocalDirectoryPath::parse(common_text) {
            Ok(path) => path,
            Err(_) => return Err(PreviewUnavailable::Repository),
        };
        let local_repository =
            match self.store.find_repository_by_canonical_git_dir(local_path).await {
                Ok(Some(repository)) => repository,
                Ok(None) => return Err(PreviewUnavailable::Repository),
                Err(_) => return Err(PreviewUnavailable::Storage),
            };
        let link = match self
            .store
            .find_repository_provider_link_by_local_repository(local_repository.id)
            .await
        {
            Ok(Some(link)) => link,
            Ok(None) => return Err(PreviewUnavailable::Repository),
            Err(_) => return Err(PreviewUnavailable::Storage),
        };
        if link.provider_repository_id.as_str() != request.identity.provider_repository_id {
            return Err(PreviewUnavailable::Repository);
        }
        let pull_request_id = match RecordId::parse(&request.identity.pull_request_id) {
            Ok(id) => id,
            Err(_) => return Err(PreviewUnavailable::PullRequest),
        };
        let pull_request = match self.store.find_pull_request(pull_request_id).await {
            Ok(Some(pull_request)) => pull_request,
            Ok(None) => return Err(PreviewUnavailable::PullRequest),
            Err(_) => return Err(PreviewUnavailable::Storage),
        };
        if pull_request.provider_repository_id != link.provider_repository_id {
            return Err(PreviewUnavailable::PullRequest);
        }
        if pull_request.head_oid.as_str() != request.identity.revision {
            return Err(PreviewUnavailable::Revision);
        }
        Ok(ResolutionContext {
            branch_name,
            worktree_identity: Some(worktree_identity.as_str().to_owned()),
        })
    }

    pub async fn start(&self, request: StartPreviewRequest) -> Result<PreviewStartOutcome> {
        request.validate().map_err(|_| invalid())?;
        if let Some(reason) = self.recovery_unavailable {
            return Ok(PreviewStartOutcome::Unavailable(reason));
        }
        let authorization = PreviewStartAuthorization::reviewer_action(request.identity.clone())
            .map_err(|_| invalid())?;
        let context = match self.check_source(&request).await {
            Ok(context) => context,
            Err(reason) => return Ok(PreviewStartOutcome::Unavailable(reason)),
        };
        let settings = match self.store.get_preview_settings(request.identity.clone()) {
            Ok(Some(settings)) => settings,
            Ok(None) => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
            Err(_) => return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        let layers = match self.store.get_preview_layers(request.identity.clone()) {
            Ok(Some(layers)) => layers,
            Ok(None) => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
            Err(_) => return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        let proposal = match resolve_preview_proposal(&layers, &context) {
            Ok(Some(proposal)) => proposal,
            Ok(None) | Err(_) => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
        };
        if !settings
            .local_authorization
            .as_ref()
            .is_some_and(|authorization| authorization.validate(&proposal).is_ok())
        {
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Authorization));
        }
        let mut live = self.live.lock().map_err(|_| state_error())?;
        if live.contains_key(&request.identity) {
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
        }
        let session = match self
            .store
            .begin_preview_session_for_pull_request(request.identity.clone())
        {
            Ok(Some(session)) => session,
            Ok(None) => return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Revision)),
            Err(Error::Validation { .. }) => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
            }
            Err(_) => return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        Self::register_preparing(&mut live, &session)?;
        drop(live);
        let repository_path = request.repository_path;
        let store = Arc::clone(&self.store);
        let snapshot_identity = session.identity.clone();
        let snapshot_generation = session.generation;
        let prepared = tokio::task::spawn_blocking(move || {
            let mut record_failed = false;
            let result = prepare_preview_workspace_recorded(
                &authorization,
                &repository_path,
                &proposal,
                |path| {
                    let path = path.to_str().ok_or_else(invalid)?;
                    store
                        .record_preview_snapshot(
                            snapshot_identity,
                            snapshot_generation,
                            path.to_owned(),
                        )
                        .map_err(|error| {
                            record_failed = true;
                            error
                        })
                },
            );
            (result, record_failed)
        })
        .await;
        let workspace = match prepared {
            Ok((Ok(workspace), _)) => workspace,
            Ok((Err(error), record_failed)) => {
                let cleanup_error = matches!(error, Error::LocalCheckCleanupFailed { .. });
                self.fail_preparation(&session, cleanup_error)?;
                let unavailable = if record_failed {
                    PreviewUnavailable::Storage
                } else {
                    PreviewUnavailable::Workspace
                };
                return Ok(PreviewStartOutcome::Unavailable(unavailable));
            }
            Err(_) => {
                self.fail_preparation(&session, true)?;
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Workspace));
            }
        };
        let pull_request_id = RecordId::parse(&session.identity.pull_request_id)?;
        let latest = self.store.find_pull_request(pull_request_id).await;
        match latest {
            Ok(Some(pull_request))
                if pull_request.head_oid.as_str() == session.identity.revision
                    && pull_request.provider_repository_id.as_str()
                        == session.identity.provider_repository_id => {}
            Ok(_) => {
                self.discard_preparation(session, workspace, PreviewStopReason::Superseded)?;
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Revision));
            }
            Err(_) => {
                self.discard_preparation(session, workspace, PreviewStopReason::Disconnected)?;
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage));
            }
        }
        let mut live = self.live.lock().map_err(|_| state_error())?;
        if matches!(
            live.get(&session.identity),
            Some(PreviewWorkspace::Preparing { cancelled: true })
        ) {
            drop(live);
            self.discard_preparation(session, workspace, PreviewStopReason::Cancelled)?;
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
        }
        live.insert(session.identity.clone(), PreviewWorkspace::Live(workspace));
        Ok(PreviewStartOutcome::Session(session))
    }

    pub fn stop(
        &self,
        identity: PreviewIdentity,
        generation: u64,
    ) -> Result<PreviewSessionOutcome> {
        let mut live = match self.live.lock() {
            Ok(live) => live,
            Err(_) => return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        let current = match self.store.get_preview_session(identity.clone()) {
            Ok(Some(current)) => current,
            Ok(None) => {
                return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace));
            }
            Err(_) => return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        if current.generation != generation {
            return Err(invalid());
        }
        let Some(entry) = live.get_mut(&identity) else {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace));
        };
        if let PreviewWorkspace::Preparing { cancelled } = entry {
            if *cancelled {
                return Ok(PreviewSessionOutcome::Session(current));
            }
            let stopping = self.store.advance_preview_session(
                identity,
                generation,
                PreviewPhase::Stopping,
                None,
                Some(PreviewStopReason::Cancelled),
                false,
            )?;
            *cancelled = true;
            return Ok(PreviewSessionOutcome::Session(stopping));
        }
        let stopping = self.store.advance_preview_session(
            identity.clone(),
            generation,
            PreviewPhase::Stopping,
            None,
            Some(PreviewStopReason::Cancelled),
            false,
        )?;
        let workspace = match live.remove(&identity).ok_or_else(state_error)? {
            PreviewWorkspace::Live(workspace) => workspace,
            PreviewWorkspace::Preparing { .. } => return Err(state_error()),
        };
        match workspace.remove() {
            Ok(()) => {
                self.store.clear_preview_snapshot(identity.clone(), generation)?;
                self.store
                    .advance_preview_session(
                        identity,
                        stopping.generation,
                        PreviewPhase::Stopped,
                        None,
                        Some(PreviewStopReason::Cancelled),
                        false,
                    )
                    .map(PreviewSessionOutcome::Session)
            }
            Err(_) => self
                .store
                .advance_preview_session(
                    identity,
                    stopping.generation,
                    PreviewPhase::Failed,
                    Some(PreviewFailure::Cleanup),
                    Some(PreviewStopReason::CleanupFailed),
                    true,
                )
                .map(PreviewSessionOutcome::Session),
        }
    }
}
