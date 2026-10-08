use std::collections::BTreeMap;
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
) -> Result<git_engine::LocalCheckWorktree> {
    proposal.validate().map_err(|_| invalid())?;
    let workspace = git_engine::create_local_check_worktree(
        repository_path,
        &authorization.identity().revision,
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
    live: Mutex<BTreeMap<PreviewIdentity, git_engine::LocalCheckWorktree>>,
    recovery_available: bool,
}

impl PreviewService {
    fn discard_preparation(
        &self,
        session: PreviewSession,
        workspace: git_engine::LocalCheckWorktree,
        reason: PreviewStopReason,
    ) -> Result<()> {
        let transition = self.store.advance_preview_session(
            session.identity.clone(),
            session.generation,
            PreviewPhase::Stopping,
            None,
            Some(reason),
            false,
        );
        let cleanup = workspace.remove();
        transition?;
        match cleanup {
            Ok(()) => {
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
        let recovery_available = store.recover_preview_sessions().is_ok();
        Self { store, live: Mutex::new(BTreeMap::new()), recovery_available }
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
        self.store.put_preview_proposal(identity, proposal)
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
        if !self.recovery_available {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage));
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
        } else {
            Ok(PreviewSessionOutcome::Session(session.after_restart()))
        }
    }

    async fn check_source(&self, request: &StartPreviewRequest) -> Option<PreviewUnavailable> {
        let common = match git_engine::repository_identity(&request.repository_path) {
            Ok(common) => common,
            Err(_) => return Some(PreviewUnavailable::Repository),
        };
        let actual = match RepositoryIdentity::from_directory(&common) {
            Ok(identity) => identity,
            Err(_) => return Some(PreviewUnavailable::Repository),
        };
        if actual.as_str() != request.identity.repository_identity {
            return Some(PreviewUnavailable::Repository);
        }
        let Some(common_text) = common.to_str() else {
            return Some(PreviewUnavailable::Repository);
        };
        let local_path = match LocalDirectoryPath::parse(common_text) {
            Ok(path) => path,
            Err(_) => return Some(PreviewUnavailable::Repository),
        };
        let local_repository =
            match self.store.find_repository_by_canonical_git_dir(local_path).await {
                Ok(Some(repository)) => repository,
                Ok(None) => return Some(PreviewUnavailable::Repository),
                Err(_) => return Some(PreviewUnavailable::Storage),
            };
        let link = match self
            .store
            .find_repository_provider_link_by_local_repository(local_repository.id)
            .await
        {
            Ok(Some(link)) => link,
            Ok(None) => return Some(PreviewUnavailable::Repository),
            Err(_) => return Some(PreviewUnavailable::Storage),
        };
        if link.provider_repository_id.as_str() != request.identity.provider_repository_id {
            return Some(PreviewUnavailable::Repository);
        }
        let pull_request_id = match RecordId::parse(&request.identity.pull_request_id) {
            Ok(id) => id,
            Err(_) => return Some(PreviewUnavailable::PullRequest),
        };
        let pull_request = match self.store.find_pull_request(pull_request_id).await {
            Ok(Some(pull_request)) => pull_request,
            Ok(None) => return Some(PreviewUnavailable::PullRequest),
            Err(_) => return Some(PreviewUnavailable::Storage),
        };
        if pull_request.provider_repository_id != link.provider_repository_id {
            return Some(PreviewUnavailable::PullRequest);
        }
        if pull_request.head_oid.as_str() != request.identity.revision {
            return Some(PreviewUnavailable::Revision);
        }
        None
    }

    pub async fn start(&self, request: StartPreviewRequest) -> Result<PreviewStartOutcome> {
        request.validate().map_err(|_| invalid())?;
        if !self.recovery_available {
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage));
        }
        let authorization = PreviewStartAuthorization::reviewer_action(request.identity.clone())
            .map_err(|_| invalid())?;
        if let Some(reason) = self.check_source(&request).await {
            return Ok(PreviewStartOutcome::Unavailable(reason));
        }
        let settings = match self.store.get_preview_settings(request.identity.clone()) {
            Ok(Some(settings)) => settings,
            Ok(None) => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
            Err(_) => return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        if settings.local_authorization.is_none() {
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Authorization));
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
        let repository_path = request.repository_path;
        let proposal = settings.proposal;
        let prepared = tokio::task::spawn_blocking(move || {
            prepare_preview_workspace(&authorization, &repository_path, &proposal)
        })
        .await;
        let workspace = match prepared {
            Ok(Ok(workspace)) => workspace,
            Ok(Err(error)) => {
                let cleanup_error = matches!(error, Error::LocalCheckCleanupFailed { .. });
                self.store.advance_preview_session(
                    session.identity.clone(),
                    session.generation,
                    PreviewPhase::Failed,
                    Some(PreviewFailure::Workspace),
                    None,
                    cleanup_error,
                )?;
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Workspace));
            }
            Err(_) => {
                self.store.advance_preview_session(
                    session.identity.clone(),
                    session.generation,
                    PreviewPhase::Failed,
                    Some(PreviewFailure::Workspace),
                    None,
                    true,
                )?;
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
        let mut live = match self.live.lock() {
            Ok(live) => live,
            Err(_) => {
                let cleanup_error = workspace.remove().is_err();
                self.store.advance_preview_session(
                    session.identity.clone(),
                    session.generation,
                    PreviewPhase::Failed,
                    Some(if cleanup_error {
                        PreviewFailure::Cleanup
                    } else {
                        PreviewFailure::Unknown
                    }),
                    None,
                    cleanup_error,
                )?;
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage));
            }
        };
        if live.contains_key(&session.identity) {
            workspace.remove()?;
            return Err(invalid());
        }
        live.insert(session.identity.clone(), workspace);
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
        let Some(current) = self.store.get_preview_session(identity.clone())? else {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace));
        };
        if current.generation != generation {
            return Err(invalid());
        }
        if !live.contains_key(&identity) {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace));
        }
        let stopping = self.store.advance_preview_session(
            identity.clone(),
            generation,
            PreviewPhase::Stopping,
            None,
            Some(PreviewStopReason::Cancelled),
            false,
        )?;
        let workspace = live.remove(&identity).ok_or_else(state_error)?;
        match workspace.remove() {
            Ok(()) => self
                .store
                .advance_preview_session(
                    identity,
                    stopping.generation,
                    PreviewPhase::Stopped,
                    None,
                    Some(PreviewStopReason::Cancelled),
                    false,
                )
                .map(PreviewSessionOutcome::Session),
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
