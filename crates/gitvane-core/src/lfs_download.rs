use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential,
    GitEnvironmentPolicy, LfsObject, RemoteIntent,
};
use providers::lfs::{LfsEndpoint, LfsProgress, LfsTrust, fetch_object, request_download};
use shared_errors::{Error, JobCancellationCause, LfsDownloadRefusal, Result};
use shared_types::{LfsDownloadRequest, LfsDownloadResult, LfsPreviewUse};
use tokio::sync::{Semaphore, SemaphorePermit, TryAcquireError};

use crate::remote_routing;
use crate::stack_submission_session::{StoreOpener, git_config_source, linked_repository_source};

const LFS_DOWNLOADS_LOCK_POISONED: &str = "the Git LFS downloads registry lock is poisoned";
const LFS_BLOCKING_TASK_FAILED: &str = "a Git LFS download's blocking work could not complete";
const DOWNLOAD_CANCEL_REASON: &str = "the Git LFS object download was cancelled";
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(50);

const MAX_CONCURRENT_LFS_DOWNLOADS: usize = 4;
const BATCH_CREDENTIAL_KINDS: AllowedCredentialKinds = AllowedCredentialKinds {
    default_helper: true,
    username: false,
    ssh_agent: false,
    user_pass_plaintext: true,
};

pub struct LfsDownloads {
    in_flight: Mutex<HashSet<String>>,
    concurrency: Semaphore,
}

impl Default for LfsDownloads {
    fn default() -> Self {
        Self::new()
    }
}

impl LfsDownloads {
    pub fn new() -> Self {
        Self {
            in_flight: Mutex::new(HashSet::new()),
            concurrency: Semaphore::new(MAX_CONCURRENT_LFS_DOWNLOADS),
        }
    }

    fn reserve(&self, key: &str) -> Result<Reservation<'_>> {
        fn already_running() -> Error {
            Error::LfsDownload { host: None, reason: LfsDownloadRefusal::AlreadyRunning }
        }
        {
            let mut in_flight = self.in_flight.lock().map_err(|_| lock_poisoned())?;
            if !in_flight.insert(key.to_owned()) {
                return Err(already_running());
            }
        }
        let permit = match self.concurrency.try_acquire() {
            Ok(permit) => permit,
            Err(TryAcquireError::NoPermits | TryAcquireError::Closed) => {
                self.in_flight.lock().map_err(|_| lock_poisoned())?.remove(key);
                return Err(Error::LfsDownload {
                    host: None,
                    reason: LfsDownloadRefusal::TooManyWaiting,
                });
            }
        };
        Ok(Reservation { downloads: self, key: key.to_owned(), _permit: permit })
    }
}

fn recovered_in_flight(
    in_flight: &Mutex<HashSet<String>>,
) -> std::sync::MutexGuard<'_, HashSet<String>> {
    match in_flight.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

struct Reservation<'a> {
    downloads: &'a LfsDownloads,
    key: String,
    _permit: SemaphorePermit<'a>,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        recovered_in_flight(&self.downloads.in_flight).remove(&self.key);
    }
}

fn lock_poisoned() -> Error {
    Error::Ipc { detail: LFS_DOWNLOADS_LOCK_POISONED.to_owned() }
}

fn blocking_task_failed() -> Error {
    Error::Ipc { detail: LFS_BLOCKING_TASK_FAILED.to_owned() }
}

async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|_| blocking_task_failed())?
}

fn cancelled(query_key: &str) -> Error {
    Error::JobCancelled {
        query_key: query_key.to_owned(),
        sequence: 0,
        reason: DOWNLOAD_CANCEL_REASON.to_owned(),
        cause: JobCancellationCause::RequestedByUser,
    }
}

async fn watch_for_cancel(progress: &dyn LfsProgress) {
    while !progress.cancelled() {
        tokio::time::sleep(CANCEL_POLL_INTERVAL).await;
    }
}

async fn racing_cancel<T>(
    progress: &dyn LfsProgress,
    query_key: &str,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {
        () = watch_for_cancel(progress) => Err(cancelled(query_key)),
        result = future => result,
    }
}

enum Prepared {
    AlreadyPresent { size: u64 },
    Ready(Box<PreparedDownload>),
}

struct PreparedDownload {
    object: LfsObject,
    endpoint: LfsEndpoint,
    credential: Option<GitCredential>,
}

fn resolved_remote_name(repo_path: &str, requested: Option<&str>) -> Result<String> {
    if let Some(name) = requested {
        return Ok(name.to_owned());
    }
    let remotes = git_engine::list_remotes(repo_path)?;
    crate::review_checkout::default_remote_name(&remotes, None)
        .map(str::to_owned)
        .ok_or(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::NoRemote })
}

fn prepare_download(
    repo_path: &str,
    blob_oid: &str,
    preview: LfsPreviewUse,
    requested_remote: Option<&str>,
    credentials: &dyn CredentialSource,
    allow_server: Option<&str>,
    allow_storage: Option<&str>,
) -> Result<Prepared> {
    let object = git_engine::lfs_object_to_download(repo_path, blob_oid, preview)?;
    if git_engine::lfs_object_is_stored(repo_path, &object)? {
        return Ok(Prepared::AlreadyPresent { size: object.size() });
    }
    let remote_name = resolved_remote_name(repo_path, requested_remote)?;
    let source = git_engine::lfs_endpoint_source(
        repo_path,
        &remote_name,
        GitEnvironmentPolicy::HonourCaller,
        allow_server,
    )?;
    let endpoint = LfsEndpoint::new(&source, allow_storage)?;
    if source.is_foreign() {
        return Ok(Prepared::Ready(Box::new(PreparedDownload {
            object,
            endpoint,
            credential: None,
        })));
    }
    let credential_request = CredentialRequest::for_remote_url(
        source.url(),
        None,
        BATCH_CREDENTIAL_KINDS,
        RemoteIntent::Fetch,
    )?;
    let credential = match credentials.credential(&credential_request) {
        Ok(credential @ GitCredential::UserPassPlaintext { .. }) => Some(credential),
        Ok(
            GitCredential::DefaultHelper
            | GitCredential::Username { .. }
            | GitCredential::SshAgent { .. },
        ) => None,
        Err(Error::MissingCredential { .. }) => None,
        Err(error) => return Err(error),
    };
    if source.needs_account() && credential.is_none() {
        return Err(Error::LfsDownload {
            host: Some(source.remote().host().to_owned()),
            reason: LfsDownloadRefusal::SshNeedsAccount,
        });
    }
    Ok(Prepared::Ready(Box::new(PreparedDownload { object, endpoint, credential })))
}

pub async fn download_lfs_object(
    downloads: &LfsDownloads,
    open_store: StoreOpener,
    common_directory: PathBuf,
    repo_path: &str,
    request: &LfsDownloadRequest,
    progress: &dyn LfsProgress,
) -> Result<LfsDownloadResult> {
    if remote_routing::is_remote(repo_path)? {
        return Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::RemoteWorkspace });
    }
    let requested_remote = request.remote_name.clone();
    let helper = git_config_source(Path::new(repo_path));
    let credentials = linked_repository_source(open_store, common_directory, helper);

    let blocking_repo_path = repo_path.to_owned();
    let blocking_blob_oid = request.blob_oid.clone();
    let preview = request.preview;
    let allow_server = request.allow_server.clone();
    let allow_storage = request.allow_storage.clone();
    let blocking_credentials = Arc::clone(&credentials);
    let prepared = racing_cancel(
        progress,
        &request.blob_oid,
        run_blocking(move || {
            prepare_download(
                &blocking_repo_path,
                &blocking_blob_oid,
                preview,
                requested_remote.as_deref(),
                blocking_credentials.as_ref(),
                allow_server.as_deref(),
                allow_storage.as_deref(),
            )
        }),
    )
    .await?;
    let (object, endpoint, git_credential) = match prepared {
        Prepared::AlreadyPresent { size } => {
            return Ok(LfsDownloadResult { host: None, size, already_present: true });
        }
        Prepared::Ready(download) => {
            let PreparedDownload { object, endpoint, credential } = *download;
            (object, endpoint, credential)
        }
    };

    let key = format!("{repo_path}:{}", object.oid());
    let reservation = downloads.reserve(&key)?;

    let authentication =
        git_credential.as_ref().map(|credential| (credential, credentials.as_ref()));
    let bytes = download_bytes(&object, &endpoint, authentication, progress).await?;

    if progress.cancelled() {
        return Err(cancelled(object.oid()));
    }
    let blocking_repo_path = repo_path.to_owned();
    let blocking_object = object.clone();
    run_blocking(move || {
        git_engine::store_lfs_object(&blocking_repo_path, &blocking_object, &bytes)
    })
    .await?;
    drop(reservation);

    Ok(LfsDownloadResult {
        host: Some(endpoint.host().to_owned()),
        size: object.size(),
        already_present: false,
    })
}

async fn download_bytes(
    object: &LfsObject,
    endpoint: &LfsEndpoint,
    authentication: Option<(&GitCredential, &dyn CredentialSource)>,
    progress: &dyn LfsProgress,
) -> Result<Vec<u8>> {
    let transport =
        racing_cancel(progress, object.oid(), endpoint.transport(&LfsTrust::none())).await?;
    let batch = racing_cancel(
        progress,
        object.oid(),
        request_download(
            &transport,
            endpoint,
            authentication.map(|(credential, _)| credential),
            object,
        ),
    )
    .await;
    if let Some((_, credentials)) = authentication {
        match &batch {
            Ok(_) => credentials.authenticated(),
            Err(Error::LfsDownload { reason: LfsDownloadRefusal::SignInRefused, .. }) => {
                credentials.rejected()
            }
            Err(_) => {}
        }
    }
    let action = batch?;
    racing_cancel(
        progress,
        object.oid(),
        fetch_object(&action, endpoint, &LfsTrust::none(), object, progress),
    )
    .await
}

pub async fn download_remote_lfs_object(
    downloads: &LfsDownloads,
    session: &workspace_runtime::dashboard_session::DashboardSession,
    repo_path: &str,
    request: &LfsDownloadRequest,
    progress: &dyn LfsProgress,
) -> Result<LfsDownloadResult> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use workspace_runtime::mutations::MutationOperation;
    use workspace_runtime::reads::ReadOperation;

    if !remote_routing::is_remote(repo_path)? {
        return Err(remote_routing::unsupported());
    }
    let operation = ReadOperation::LfsDownloadInfo {
        blob_oid: request.blob_oid.clone(),
        preview: request.preview,
        remote_name: request.remote_name.clone(),
    };
    let info = racing_cancel(
        progress,
        &request.blob_oid,
        session.read(PathBuf::from(repo_path), operation),
    )
    .await?
    .into_lfs_download_info()?;
    let object = LfsObject::from_pointer(&info.oid, info.size, request.preview)?;
    let source = git_engine::LfsEndpointSource::from_remote_workspace(
        info.endpoint_url,
        request.allow_server.as_deref(),
    )?;
    let endpoint = LfsEndpoint::new(&source, None)?;
    let key = format!("{repo_path}:{}", object.oid());
    let _reservation = downloads.reserve(&key)?;
    let bytes = download_bytes(&object, &endpoint, None, progress).await?;
    if progress.cancelled() {
        return Err(cancelled(object.oid()));
    }
    session
        .mutate(
            PathBuf::from(repo_path),
            MutationOperation::StoreLfsObject {
                blob_oid: request.blob_oid.clone(),
                bytes_base64: STANDARD.encode(bytes),
            },
        )
        .await?
        .into_store_lfs_object()?;
    Ok(LfsDownloadResult {
        host: Some(endpoint.host().to_owned()),
        size: object.size(),
        already_present: false,
    })
}
