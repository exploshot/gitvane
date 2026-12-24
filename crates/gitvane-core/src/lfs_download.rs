use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential,
    GitEnvironmentPolicy, LfsObject, RemoteIntent,
};
use providers::lfs::{LfsEndpoint, LfsProgress, LfsTrust, fetch_object, request_download};
use providers::transport::{ReqwestTransport, TransportConfig};
use shared_errors::{Error, LfsDownloadRefusal, Result};
use shared_types::{LfsDownloadRequest, LfsDownloadResult, LfsPreviewUse};
use tokio::sync::{Semaphore, SemaphorePermit, TryAcquireError};

use crate::remote_routing;
use crate::stack_submission_session::{StoreOpener, git_config_source, linked_repository_source};

const LFS_DOWNLOADS_LOCK_POISONED: &str = "the Git LFS downloads registry lock is poisoned";
const LFS_BLOCKING_TASK_FAILED: &str = "a Git LFS download's blocking work could not complete";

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
                if let Ok(mut in_flight) = self.in_flight.lock() {
                    in_flight.remove(key);
                }
                return Err(Error::LfsDownload {
                    host: None,
                    reason: LfsDownloadRefusal::TooManyWaiting,
                });
            }
        };
        Ok(Reservation { downloads: self, key: key.to_owned(), _permit: permit })
    }
}

struct Reservation<'a> {
    downloads: &'a LfsDownloads,
    key: String,
    _permit: SemaphorePermit<'a>,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if let Ok(mut in_flight) = self.downloads.in_flight.lock() {
            in_flight.remove(&self.key);
        }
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

const DEFAULT_REMOTE_NAME: &str = "origin";

enum Prepared {
    AlreadyPresent { size: u64 },
    Ready { object: LfsObject, endpoint: LfsEndpoint, credential: Option<GitCredential> },
}

fn prepare_download(
    repo_path: &str,
    blob_oid: &str,
    preview: LfsPreviewUse,
    remote_name: &str,
    credentials: &dyn CredentialSource,
) -> Result<Prepared> {
    let object = git_engine::lfs_object_to_download(repo_path, blob_oid, preview)?;
    if git_engine::lfs_object_is_stored(repo_path, &object)? {
        return Ok(Prepared::AlreadyPresent { size: object.size() });
    }
    let source = git_engine::lfs_endpoint_source(
        repo_path,
        remote_name,
        GitEnvironmentPolicy::HonourCaller,
    )?;
    let endpoint = LfsEndpoint::new(&source)?;
    let credential_request = CredentialRequest::for_remote_url(
        source.url(),
        None,
        BATCH_CREDENTIAL_KINDS,
        RemoteIntent::Fetch,
    )?;
    let credential = match credentials.credential(&credential_request) {
        Ok(credential @ GitCredential::UserPassPlaintext { .. }) => Some(credential),
        Ok(_) => None,
        Err(Error::MissingCredential { .. }) => None,
        Err(error) => return Err(error),
    };
    Ok(Prepared::Ready { object, endpoint, credential })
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
    let remote_name = match request.remote_name.as_deref() {
        Some(name) => name.to_owned(),
        None => DEFAULT_REMOTE_NAME.to_owned(),
    };
    let helper = git_config_source(Path::new(repo_path));
    let credentials = linked_repository_source(open_store, common_directory, helper);

    let blocking_repo_path = repo_path.to_owned();
    let blocking_blob_oid = request.blob_oid.clone();
    let preview = request.preview;
    let blocking_credentials = Arc::clone(&credentials);
    let prepared = run_blocking(move || {
        prepare_download(
            &blocking_repo_path,
            &blocking_blob_oid,
            preview,
            &remote_name,
            blocking_credentials.as_ref(),
        )
    })
    .await?;
    let (object, endpoint, git_credential) = match prepared {
        Prepared::AlreadyPresent { size } => {
            return Ok(LfsDownloadResult { host: None, size, already_present: true });
        }
        Prepared::Ready { object, endpoint, credential } => (object, endpoint, credential),
    };

    let key = format!("{repo_path}:{}", object.oid());
    let reservation = downloads.reserve(&key)?;

    let transport = ReqwestTransport::new(TransportConfig::default())?;
    let action = request_download(&transport, &endpoint, git_credential.as_ref(), &object).await?;
    let bytes = fetch_object(&action, &endpoint, &LfsTrust::none(), &object, progress).await?;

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
