use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use gitvane_core::agent_run_egress::install_gateways;
use gitvane_core::agent_run_setup::discover_packaged_resource_directory;
use gitvane_core::preview_images::PreviewImages;
use shared_errors::{Error, Result};
use shared_types::preview::{
    PreviewAdapterSnapshot, PreviewApproval, PreviewConfigurationEdit, PreviewExportOutcome,
    PreviewIdentity, PreviewProposal, PreviewSessionOutcome, PreviewStartOutcome,
    PreviewUnavailable, StartPreviewRequest,
};
use shared_types::preview_images::PreviewImagesState;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::guest_layers;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::preview::{
    PreviewLaunch, PreviewPairStart, PreviewReview, PreviewService, comparison_session_capacity,
};
use workspace_runtime::preview_adapter::read_report;
use workspace_runtime::preview_images::preview_image_plan;
use workspace_runtime::preview_routes::PreviewFileRoutes;
use workspace_runtime::preview_setup::{PreviewSetup, PreviewSetupChange};

use crate::model::{preview_edit_result, preview_rejection_line, storable_route};

const PREVIEW_LOCK_POISONED: &str = "pull request preview service lock is poisoned";
const PREVIEW_PATH_NOT_TEXT: &str = "repository path is not valid text";
const PREVIEW_STOP_OPERATION: &str = "preview_stop";
const PREVIEW_SESSION_OPERATION: &str = "preview_session";
const PREVIEW_CLOSE_OPERATION: &str = "preview_close";
const PREVIEW_PAGE_OPERATION: &str = "preview_page";
const PREVIEW_REPORT_OPERATION: &str = "preview_report";
const PREVIEW_PUBLISH_OPERATION: &str = "preview_publish";
const PREVIEW_COPY_OPERATION: &str = "preview_copy_configuration";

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

async fn admitted(service: &PreviewService, path: &Path) -> Result<Option<PreviewUnavailable>> {
    match service.admit_repository(repository_text(path)?).await {
        Ok(()) => Ok(None),
        Err(error) if repository_unavailable(&error) => Ok(Some(PreviewUnavailable::Repository)),
        Err(error) => Err(error),
    }
}

impl PreviewHost {
    pub fn new(store: Arc<store::SqlStore>, directory: PathBuf) -> Self {
        Self { store, directory, service: Mutex::new(None) }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn service(&self, dashboard: &DashboardSession) -> Result<Arc<PreviewService>> {
        let mut slot = self
            .service
            .lock()
            .map_err(|_| Error::Ipc { detail: PREVIEW_LOCK_POISONED.to_owned() })?;
        if let Some(service) = slot.as_ref() {
            return Ok(Arc::clone(service));
        }
        let resources = discover_packaged_resource_directory()?;
        let service = Arc::new(
            PreviewService::from_resources(
                Arc::clone(&self.store),
                &self.directory,
                resources.as_deref(),
                Arc::new(gitvane_core::guest_layers::preview_layers(
                    Arc::clone(&self.store),
                    dashboard.scheduler(),
                    self.directory.clone(),
                )),
                install_gateways(Arc::clone(&self.store)),
                gitvane_core::preview_values::preview_values(),
            )
            .with_repository_scope(dashboard.repository_scope())
            .with_scheduler(dashboard.scheduler()),
        );
        *slot = Some(Arc::clone(&service));
        Ok(service)
    }

    pub async fn stop_all(&self) -> Result<()> {
        let service = self
            .service
            .lock()
            .map_err(|_| Error::Ipc { detail: PREVIEW_LOCK_POISONED.to_owned() })?
            .clone();
        match service {
            Some(service) => service.stop_all().await,
            None => Ok(()),
        }
    }

    pub async fn install_guest(&self) -> Result<()> {
        fetch_guest_layer(&self.directory, guest_layers::BASE_LAYER_NAME).await
    }
}

pub async fn fetch_guest_layer(directory: &Path, name: &str) -> Result<()> {
    let fetcher =
        gitvane_core::guest_layers::fetcher(Arc::new(store::open_peer_sql_store(directory)?))?;
    guest_layers::fetch(directory, name, &fetcher).await.map(|_| ())
}

pub async fn preflight(
    service: Arc<PreviewService>,
) -> Result<Vec<shared_types::preview::PreviewUnavailable>> {
    service.preflight().await
}

pub async fn open(
    service: Arc<PreviewService>,
    dashboard: Arc<DashboardSession>,
    path: PathBuf,
    pull_request_id: String,
    revision: String,
) -> Result<PreviewReview> {
    let common = match dashboard.granted_common(&path) {
        Ok(common) => common,
        Err(error) if repository_unavailable(&error) => {
            return Ok(PreviewReview::Unavailable(PreviewUnavailable::Repository));
        }
        Err(error) => return Err(error),
    };
    service.open_review(&common, repository_text(&path)?, &pull_request_id, &revision).await
}

pub type PreviewImagesFetched = (Option<Result<PreviewImagesState>>, Option<Error>);

pub async fn with_images(
    service: &PreviewService,
    data_dir: &Path,
    path: &Path,
    mut review: PreviewReview,
) -> PreviewReview {
    if let PreviewReview::Opened(opened) = &mut review {
        let identity = opened.identity.clone();
        let images = async {
            let repository = repository_text(path)?;
            let Some(plan) = preview_image_plan(service, repository, identity).await? else {
                return Ok(None);
            };
            PreviewImages::public(data_dir).state(&plan).await.map(Some)
        };
        opened.images = images.await.transpose();
    }
    review
}

pub async fn fetch_images(
    service: Arc<PreviewService>,
    scheduler: GitScheduler,
    data_dir: PathBuf,
    path: PathBuf,
    identity: PreviewIdentity,
    shown: PreviewImagesState,
) -> Result<PreviewImagesFetched> {
    let repository = repository_text(&path)?;
    let Some(plan) = preview_image_plan(&service, repository, identity).await? else {
        return Ok((None, None));
    };
    let images = PreviewImages::public(&data_dir);
    let fetched = async {
        if !shown.approved {
            images.approve(&plan, &shown.approval_sha256).await?;
        }
        images.schedule_fetch(&scheduler, plan.clone()).await
    };
    let failure = fetched.await.err();
    Ok((Some(images.state(&plan).await), failure))
}

pub async fn approve(
    service: Arc<PreviewService>,
    dashboard: Arc<DashboardSession>,
    path: PathBuf,
    identity: PreviewIdentity,
    digest: String,
    approval: PreviewApproval,
) -> Result<PreviewReview> {
    let pull_request_id = identity.pull_request_id.clone();
    let revision = identity.revision.clone();
    service.approve(identity, digest, approval)?;
    open(service, dashboard, path, pull_request_id, revision).await
}

pub async fn configuration_has_comments(
    service: Arc<PreviewService>,
    path: PathBuf,
) -> Result<bool> {
    service.configuration_has_comments(repository_text(&path)?).await?.map_err(|rejection| {
        Error::Validation { reason: preview_rejection_line(rejection).to_owned() }
    })
}

pub async fn setup(
    service: Arc<PreviewService>,
    path: PathBuf,
    identity: PreviewIdentity,
) -> Result<PreviewSetup> {
    service.setup(repository_text(&path)?, &identity).await
}

pub async fn save_setup(
    service: Arc<PreviewService>,
    path: PathBuf,
    identity: PreviewIdentity,
    change: PreviewSetupChange,
) -> Result<PreviewSetup> {
    service.save_setup(repository_text(&path)?, &identity, change).await
}

pub async fn edit(
    service: Arc<PreviewService>,
    dashboard: Arc<DashboardSession>,
    path: PathBuf,
    identity: PreviewIdentity,
    edit: PreviewConfigurationEdit,
) -> Result<PreviewReview> {
    let pull_request_id = identity.pull_request_id.clone();
    let revision = identity.revision.clone();
    let backend = edit.backend.clone();
    if edit.changes_file() {
        let repository = repository_text(&path)?;
        preview_edit_result(service.edit_configuration(repository, identity.clone(), edit).await?)?;
    }
    if let Some(backend) = backend {
        service.set_backend(identity, backend)?;
    }
    open(service, dashboard, path, pull_request_id, revision).await
}

pub async fn use_checkout(
    service: Arc<PreviewService>,
    dashboard: Arc<DashboardSession>,
    path: PathBuf,
    identity: PreviewIdentity,
) -> Result<PreviewReview> {
    let pull_request_id = identity.pull_request_id.clone();
    let revision = identity.revision.clone();
    preview_edit_result(
        service.use_checkout_configuration(repository_text(&path)?, identity).await?,
    )?;
    open(service, dashboard, path, pull_request_id, revision).await
}

pub async fn copy_configuration(
    service: Arc<PreviewService>,
    dashboard: Arc<DashboardSession>,
    path: PathBuf,
    source: PreviewIdentity,
    target: PreviewIdentity,
) -> Result<PreviewReview> {
    let pull_request_id = target.pull_request_id.clone();
    let revision = target.revision.clone();
    let copying = Arc::clone(&service);
    run_blocking(PREVIEW_COPY_OPERATION, move || copying.copy_configuration(source, target))
        .await?;
    open(service, dashboard, path, pull_request_id, revision).await
}

pub async fn kept_place(
    service: Arc<PreviewService>,
    identity: PreviewIdentity,
) -> Result<Option<String>> {
    service.kept_place(identity).await
}

pub async fn keep_place(
    service: Arc<PreviewService>,
    path: PathBuf,
    identity: PreviewIdentity,
    route: String,
) -> Result<()> {
    if !storable_route(&route) {
        return Ok(());
    }
    service.keep_place(repository_text(&path)?, identity, route).await
}

pub async fn file_routes(
    service: Arc<PreviewService>,
    path: PathBuf,
    revision: String,
    source_prefix: String,
    file: String,
    cancel: Arc<AtomicBool>,
) -> Result<PreviewFileRoutes> {
    service.file_routes(repository_text(&path)?, revision, source_prefix, file, cancel).await
}

pub async fn export(
    service: Arc<PreviewService>,
    path: PathBuf,
    proposal: PreviewProposal,
) -> Result<PreviewExportOutcome> {
    if let Some(reason) = admitted(&service, &path).await? {
        return Ok(PreviewExportOutcome::Unavailable(reason));
    }
    service.export_configuration(repository_text(&path)?, proposal).await
}

pub async fn start(
    service: Arc<PreviewService>,
    path: PathBuf,
    identity: PreviewIdentity,
) -> Result<PreviewLaunch> {
    let repository_path = repository_text(&path)?.to_owned();
    Ok(match service.start(StartPreviewRequest { repository_path, identity }).await? {
        PreviewStartOutcome::Session(session) => {
            PreviewLaunch { session: PreviewSessionOutcome::Session(session), started: true }
        }
        PreviewStartOutcome::Unavailable(reason) => {
            PreviewLaunch { session: PreviewSessionOutcome::Unavailable(reason), started: false }
        }
    })
}

pub async fn start_pair(
    service: Arc<PreviewService>,
    path: PathBuf,
    identities: [PreviewIdentity; 2],
) -> Result<PreviewPairStart> {
    let capacity = comparison_session_capacity()?;
    service.start_pair(repository_text(&path)?, identities, capacity).await
}

pub async fn close(
    service: Arc<PreviewService>,
    identity: PreviewIdentity,
    generation: u64,
) -> Result<()> {
    run_blocking(PREVIEW_CLOSE_OPERATION, move || service.stop(identity, generation).map(|_| ()))
        .await
}

pub async fn page_address(
    service: Arc<PreviewService>,
    identity: PreviewIdentity,
    generation: u64,
) -> Result<Option<(String, String)>> {
    run_blocking(PREVIEW_PAGE_OPERATION, move || {
        let url = service.bootstrap_url(&identity, generation)?;
        Ok(url.zip(service.source_prefix(&identity, generation)?))
    })
    .await
}

pub async fn report(
    source_prefix: String,
    message: String,
    changed: Vec<String>,
) -> Result<PreviewAdapterSnapshot> {
    run_blocking(PREVIEW_REPORT_OPERATION, move || read_report(&message, &source_prefix, &changed))
        .await
}

pub async fn publish(
    service: Arc<PreviewService>,
    (identity, generation): (PreviewIdentity, u64),
    snapshot: PreviewAdapterSnapshot,
    changed: Vec<String>,
) -> Result<bool> {
    run_blocking(PREVIEW_PUBLISH_OPERATION, move || {
        service.publish_adapter(identity, generation, snapshot, Some(changed))
    })
    .await
}

pub async fn stop(
    service: Arc<PreviewService>,
    path: PathBuf,
    identity: PreviewIdentity,
    generation: u64,
) -> Result<PreviewSessionOutcome> {
    if let Some(reason) = admitted(&service, &path).await? {
        return Ok(PreviewSessionOutcome::Unavailable(reason));
    }
    run_blocking(PREVIEW_STOP_OPERATION, move || service.stop(identity, generation)).await
}

pub async fn session(
    service: Arc<PreviewService>,
    path: PathBuf,
    identity: PreviewIdentity,
) -> Result<PreviewSessionOutcome> {
    if let Some(reason) = admitted(&service, &path).await? {
        return Ok(PreviewSessionOutcome::Unavailable(reason));
    }
    run_blocking(PREVIEW_SESSION_OPERATION, move || service.session(identity)).await
}
