use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gitvane_core::agent_run_setup::discover_packaged_gui_resource_directory;
use shared_errors::{Error, Result};
use shared_types::preview::{
    PreviewConfigurationOutcome, PreviewIdentity, PreviewIdentityOutcome, PreviewSessionOutcome,
    PreviewStartOutcome, PreviewUnavailable, StartPreviewRequest,
};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::preview::PreviewService;

use crate::model::{PreviewOpen, PreviewOpened};

const PREVIEW_LOCK_POISONED: &str = "pull request preview service lock is poisoned";
const PREVIEW_PATH_NOT_TEXT: &str = "repository path is not valid text";
const PREVIEW_STOP_OPERATION: &str = "preview_stop";
const PREVIEW_SESSION_OPERATION: &str = "preview_session";

pub struct PreviewHost {
    store: Arc<store::SqlStore>,
    directory: PathBuf,
    service: Mutex<Option<Arc<PreviewService>>>,
}

fn repository_unavailable(error: &Error) -> bool {
    matches!(
        error,
        Error::RepositoryPathUnavailable { .. }
            | Error::RepositoryNotFound { .. }
            | Error::RepositoryNotInSession { .. }
    )
}

fn repository_text(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| Error::Validation { reason: PREVIEW_PATH_NOT_TEXT.to_owned() })
}

impl PreviewHost {
    pub fn new(store: Arc<store::SqlStore>, directory: PathBuf) -> Self {
        Self { store, directory, service: Mutex::new(None) }
    }

    pub fn service(&self, dashboard: &DashboardSession) -> Result<Arc<PreviewService>> {
        let mut slot = self
            .service
            .lock()
            .map_err(|_| Error::Ipc { detail: PREVIEW_LOCK_POISONED.to_owned() })?;
        if let Some(service) = slot.as_ref() {
            return Ok(Arc::clone(service));
        }
        let resources = discover_packaged_gui_resource_directory()?;
        let service = Arc::new(
            PreviewService::from_resources(
                Arc::clone(&self.store),
                &self.directory,
                resources.as_deref(),
            )
            .with_repository_scope(dashboard.repository_scope()),
        );
        *slot = Some(Arc::clone(&service));
        Ok(service)
    }
}

async fn seed_settings(
    service: &PreviewService,
    dashboard: &DashboardSession,
    repository: &str,
    identity: &PreviewIdentity,
) -> Result<Option<PreviewUnavailable>> {
    let context = match service.configuration_context(repository, identity).await {
        Ok(context) => context,
        Err(reason) => return Ok(Some(reason)),
    };
    let scope = dashboard.repository_scope();
    let path = Path::new(repository);
    let read = scope
        .require_granted_repository_path(path)
        .and_then(|()| scope.admit(path))
        .and_then(|admission| {
            scope.with_valid_admission(&admission, || {
                admission.with_binding(|| {
                    service.configuration_source(repository, identity, &context, false)
                })
            })
        });
    let outcome = match read {
        Ok(outcome) => outcome,
        Err(error) if repository_unavailable(&error) => {
            return Ok(Some(PreviewUnavailable::Repository));
        }
        Err(error) => return Err(error),
    };
    match outcome {
        PreviewConfigurationOutcome::Draft(draft) => {
            let draft = *draft;
            service.save_proposals(identity.clone(), draft.layers, draft.context, None)?;
            Ok(None)
        }
        PreviewConfigurationOutcome::Rejected(_) => Ok(Some(PreviewUnavailable::Configuration)),
        PreviewConfigurationOutcome::Unavailable(reason) => Ok(Some(reason)),
    }
}

pub async fn open(
    service: Arc<PreviewService>,
    dashboard: Arc<DashboardSession>,
    path: PathBuf,
    pull_request_id: String,
    revision: String,
) -> Result<PreviewOpen> {
    let common = match dashboard.granted_common(&path) {
        Ok(common) => common,
        Err(error) if repository_unavailable(&error) => {
            return Ok(PreviewOpen::Unavailable(PreviewUnavailable::Repository));
        }
        Err(error) => return Err(error),
    };
    let identity = match service.resolve_identity(&common, &pull_request_id, &revision).await {
        PreviewIdentityOutcome::Identity(identity) => identity,
        PreviewIdentityOutcome::Unavailable(reason) => {
            return Ok(PreviewOpen::Unavailable(reason));
        }
    };
    let repository = repository_text(&path)?;
    if service.settings(identity.clone())?.is_none()
        && let Some(reason) = seed_settings(&service, &dashboard, repository, &identity).await?
    {
        return Ok(PreviewOpen::Unavailable(reason));
    }
    let settings = service.settings(identity.clone())?;
    let session = session(service, identity.clone()).await?;
    Ok(PreviewOpen::Opened(Box::new(PreviewOpened { identity, settings, session })))
}

pub async fn approve(
    service: Arc<PreviewService>,
    dashboard: Arc<DashboardSession>,
    path: PathBuf,
    identity: PreviewIdentity,
    digest: String,
) -> Result<PreviewOpen> {
    let pull_request_id = identity.pull_request_id.clone();
    let revision = identity.revision.clone();
    service.approve(identity, digest)?;
    open(service, dashboard, path, pull_request_id, revision).await
}

pub async fn start(
    service: Arc<PreviewService>,
    path: PathBuf,
    identity: PreviewIdentity,
) -> Result<PreviewSessionOutcome> {
    let repository_path = repository_text(&path)?.to_owned();
    Ok(match service.start(StartPreviewRequest { repository_path, identity }).await? {
        PreviewStartOutcome::Session(session) => PreviewSessionOutcome::Session(session),
        PreviewStartOutcome::Unavailable(reason) => PreviewSessionOutcome::Unavailable(reason),
    })
}

pub async fn stop(
    service: Arc<PreviewService>,
    identity: PreviewIdentity,
    generation: u64,
) -> Result<PreviewSessionOutcome> {
    run_blocking(PREVIEW_STOP_OPERATION, move || service.stop(identity, generation)).await
}

pub async fn session(
    service: Arc<PreviewService>,
    identity: PreviewIdentity,
) -> Result<PreviewSessionOutcome> {
    run_blocking(PREVIEW_SESSION_OPERATION, move || service.session(identity)).await
}
