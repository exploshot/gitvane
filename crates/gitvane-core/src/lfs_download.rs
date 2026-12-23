use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, GitCredential, GitEnvironmentPolicy, RemoteIntent,
};
use providers::lfs::{LfsEndpoint, LfsProgress, LfsTrust, fetch_object, request_download};
use providers::transport::{ReqwestTransport, TransportConfig};
use shared_errors::{Error, LfsDownloadRefusal, Result};
use shared_types::{LfsDownloadRequest, LfsDownloadResult};
use tokio::sync::{Semaphore, SemaphorePermit, TryAcquireError};

use crate::remote_routing;
use crate::stack_submission_session::{StoreOpener, git_config_source, linked_repository_source};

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
            let mut in_flight = self.in_flight.lock().map_err(|_| already_running())?;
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

const DEFAULT_REMOTE_NAME: &str = "origin";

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
        Some(name) => name,
        None => DEFAULT_REMOTE_NAME,
    };
    let object = git_engine::lfs_object_to_download(repo_path, &request.blob_oid, request.preview)?;
    if git_engine::lfs_object_is_stored(repo_path, &object)? {
        return Ok(LfsDownloadResult { host: None, size: object.size(), already_present: true });
    }
    let key = format!("{repo_path}:{}", object.oid());
    let reservation = downloads.reserve(&key)?;

    let source = git_engine::lfs_endpoint_source(
        repo_path,
        remote_name,
        GitEnvironmentPolicy::HonourCaller,
    )?;
    let endpoint = LfsEndpoint::new(&source)?;

    let helper = git_config_source(Path::new(repo_path));
    let credentials = linked_repository_source(open_store, common_directory, helper);
    let credential_request = CredentialRequest::for_remote_url(
        source.url(),
        None,
        BATCH_CREDENTIAL_KINDS,
        RemoteIntent::Fetch,
    )?;
    let git_credential = match credentials.credential(&credential_request) {
        Ok(credential @ GitCredential::UserPassPlaintext { .. }) => Some(credential),
        _ => None,
    };

    let transport = ReqwestTransport::new(TransportConfig::default())?;
    let action = request_download(&transport, &endpoint, git_credential.as_ref(), &object).await?;
    let bytes = fetch_object(&action, &endpoint, &LfsTrust::none(), &object, progress).await?;
    git_engine::store_lfs_object(repo_path, &object, &bytes)?;
    drop(reservation);

    Ok(LfsDownloadResult {
        host: Some(endpoint.host().to_owned()),
        size: object.size(),
        already_present: false,
    })
}
