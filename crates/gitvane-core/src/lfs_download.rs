use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential,
    GitEnvironmentPolicy, LfsObject, MissingCredentialSource, RemoteIntent,
};
use providers::lfs::{
    DownloadAction, LfsEndpoint, LfsProgress, LfsTrust, fetch_object, request_download,
};
use shared_errors::{Error, JobCancellationCause, LfsDownloadRefusal, Result};
use shared_types::{LfsDownloadRequest, LfsDownloadResult};
use tokio::sync::{Semaphore, SemaphorePermit, TryAcquireError};

use crate::remote_routing;
use crate::stack_submission_session::{StoreOpener, git_config_source, linked_repository_source};

const LFS_DOWNLOADS_LOCK_POISONED: &str = "the Git LFS downloads registry lock is poisoned";
const LFS_BLOCKING_TASK_FAILED: &str = "a Git LFS download's blocking work could not complete";
const DOWNLOAD_CANCEL_REASON: &str = "the Git LFS object download was cancelled";
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(50);

pub(crate) const MAX_CONCURRENT_LFS_DOWNLOADS: usize = 4;
const ALL_ROOM: u32 = MAX_CONCURRENT_LFS_DOWNLOADS as u32;
const ROOM_PER_OBJECT: u32 = 1;
const LARGE_OBJECT_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const BATCH_CREDENTIAL_KINDS: AllowedCredentialKinds = AllowedCredentialKinds {
    default_helper: true,
    username: false,
    ssh_agent: false,
    user_pass_plaintext: true,
};

pub struct LfsDownloads {
    in_flight: Mutex<HashSet<String>>,
    concurrency: Semaphore,
    memory: Semaphore,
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
            memory: Semaphore::new(MAX_CONCURRENT_LFS_DOWNLOADS),
        }
    }

    pub(crate) fn reserve(&self, key: &str) -> Result<Reservation<'_>> {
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

    pub(crate) async fn reserve_when_free(
        &self,
        key: &str,
        progress: &dyn LfsProgress,
    ) -> Result<Reservation<'_>> {
        racing_cancel(progress, key, async {
            loop {
                match self.reserve(key) {
                    Err(Error::LfsDownload { .. }) => {
                        tokio::time::sleep(CANCEL_POLL_INTERVAL).await;
                    }
                    reserved => return reserved,
                }
            }
        })
        .await
    }

    pub(crate) async fn memory_for(
        &self,
        object: &LfsObject,
        progress: &dyn LfsProgress,
    ) -> Result<SemaphorePermit<'_>> {
        racing_cancel(progress, object.oid(), room_for(&self.memory, object)).await
    }
}

pub(crate) async fn room_for<'a>(
    room: &'a Semaphore,
    object: &LfsObject,
) -> Result<SemaphorePermit<'a>> {
    let share = if object.size() > LARGE_OBJECT_BYTES { ALL_ROOM } else { ROOM_PER_OBJECT };
    room.acquire_many(share).await.map_err(|_| blocking_task_failed())
}

fn recovered_in_flight(
    in_flight: &Mutex<HashSet<String>>,
) -> std::sync::MutexGuard<'_, HashSet<String>> {
    match in_flight.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

pub(crate) struct Reservation<'a> {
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

pub(crate) fn blocking_task_failed() -> Error {
    Error::Ipc { detail: LFS_BLOCKING_TASK_FAILED.to_owned() }
}

pub(crate) async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|_| blocking_task_failed())?
}

pub(crate) fn cancelled(query_key: &str) -> Error {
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

pub(crate) async fn racing_cancel<T>(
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

pub(crate) type SignIn = (GitCredential, Arc<dyn CredentialSource>);

struct PreparedDownload {
    object: LfsObject,
    endpoint: LfsEndpoint,
    credential: Option<SignIn>,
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

pub(crate) fn stored_sign_in(
    credentials: Arc<dyn CredentialSource>,
    request: &CredentialRequest,
) -> Result<Option<SignIn>> {
    match credentials.credential(request) {
        Ok(credential @ GitCredential::UserPassPlaintext { .. }) => {
            Ok(Some((credential, credentials)))
        }
        Ok(
            GitCredential::DefaultHelper
            | GitCredential::Username { .. }
            | GitCredential::SshAgent { .. },
        )
        | Err(Error::MissingCredential { .. } | Error::CredentialHelper { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn prepare_download(
    repo_path: &str,
    request: &LfsDownloadRequest,
    open_store: StoreOpener,
    common_directory: PathBuf,
) -> Result<Prepared> {
    let object = git_engine::lfs_object_to_download(repo_path, &request.blob_oid, request.preview)?;
    if git_engine::lfs_object_is_stored(repo_path, &object)? {
        return Ok(Prepared::AlreadyPresent { size: object.size() });
    }
    let remote_name = resolved_remote_name(repo_path, request.remote_name.as_deref())?;
    let source = git_engine::lfs_endpoint_source(
        repo_path,
        &remote_name,
        GitEnvironmentPolicy::HonourCaller,
        request.allow_server.as_deref(),
    )?;
    let endpoint = LfsEndpoint::new(&source, request.allow_storage.as_deref())?;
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
    let helper: Arc<dyn CredentialSource> = if source.needs_account() {
        Arc::new(MissingCredentialSource)
    } else {
        git_config_source(Path::new(repo_path))
    };
    let credentials = linked_repository_source(open_store, common_directory, helper);
    let credential = stored_sign_in(credentials, &credential_request)?;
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
    let blocking_repo_path = repo_path.to_owned();
    let blocking_request = request.clone();
    let prepared = racing_cancel(
        progress,
        &request.blob_oid,
        run_blocking(move || {
            prepare_download(&blocking_repo_path, &blocking_request, open_store, common_directory)
        }),
    )
    .await?;
    let (object, endpoint, credential) = match prepared {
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

    let _memory = downloads.memory_for(&object, progress).await?;
    let known = credential.as_ref().map(|(credential, _)| credential);
    let action = request_action(&object, &endpoint, known, progress).await;
    if let Some((_, credentials)) = &credential {
        match &action {
            Ok(_) => credentials.authenticated(),
            Err(Error::LfsDownload { reason: LfsDownloadRefusal::SignInRefused, .. }) => {
                credentials.rejected()
            }
            Err(_) => {}
        }
    }
    let bytes = fetch_bytes(&action?, &object, &endpoint, progress).await?;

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

pub(crate) async fn request_action(
    object: &LfsObject,
    endpoint: &LfsEndpoint,
    credential: Option<&GitCredential>,
    progress: &dyn LfsProgress,
) -> Result<DownloadAction> {
    racing_cancel(progress, object.oid(), async {
        let transport = endpoint.transport(&LfsTrust::none()).await?;
        request_download(&transport, endpoint, credential, object).await
    })
    .await
}

pub(crate) async fn fetch_bytes(
    action: &DownloadAction,
    object: &LfsObject,
    endpoint: &LfsEndpoint,
    progress: &dyn LfsProgress,
) -> Result<Vec<u8>> {
    let trust = LfsTrust::none();
    let fetching = fetch_object(action, endpoint, &trust, object, progress);
    racing_cancel(progress, object.oid(), fetching).await
}
