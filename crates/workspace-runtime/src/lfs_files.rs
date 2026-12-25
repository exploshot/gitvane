use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use git_engine::GitEnvironmentPolicy;
use shared_errors::{Error, LfsDownloadRefusal, Result};
use shared_types::remote_protocol::MAX_LFS_PART_BYTES;
use shared_types::{LeftLfsFile, LfsPart};

use crate::dashboard_reopen::RemoteReopen;
use crate::dashboard_session::DashboardSession;
use crate::jobs::JobLane;
use crate::mutations::{MutationOperation, MutationResult};
use crate::reads::{ReadOperation, ReadResult};

pub const MAX_LEFT_FILES_PER_ANSWER: usize = 1024;
const MAX_LEFT_FILES: usize = 64 * MAX_LEFT_FILES_PER_ANSWER;
const MAX_LEFT_PATH_BYTES: usize = 3 * 4096;
const LISTENER_SET: &str = "the Git LFS file listener is set already";
const INVALID_ANSWER: &str = "the remote computer named its Git LFS files in an unknown form";

type Listener = Box<dyn Fn(String, Vec<LeftLfsFile>) + Send + Sync>;
type LeftByPath = BTreeMap<String, LeftLfsFile>;

static LEFT: Mutex<BTreeMap<PathBuf, LeftByPath>> = Mutex::new(BTreeMap::new());
static LISTENER: OnceLock<Listener> = OnceLock::new();

pub trait LfsHost {
    fn read(&self, operation: ReadOperation) -> impl Future<Output = Result<ReadResult>>;
    fn mutate(&self, operation: MutationOperation) -> impl Future<Output = Result<MutationResult>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeftFiles {
    All,
    Failed,
}

fn left() -> MutexGuard<'static, BTreeMap<PathBuf, LeftByPath>> {
    match LEFT.lock() {
        Ok(left) => left,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn shared_directory(repository: &Path) -> Result<PathBuf> {
    let path = repository
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: repository.to_owned() })?;
    let (metadata, _) = git_engine::repository_metadata_with_common_pin(path)?;
    Ok(metadata.common().to_path_buf())
}

pub fn record_left_files(repository: &Path, files: Vec<LeftLfsFile>) -> Result<()> {
    let directory = shared_directory(repository)?;
    let mut left = left();
    let known = left.entry(directory).or_default();
    for file in files {
        if known.len() < MAX_LEFT_FILES || known.contains_key(&file.path) {
            known.insert(file.path.clone(), file);
        }
    }
    Ok(())
}

pub(crate) fn take_left_files(repository: &Path) -> Result<Vec<LeftLfsFile>> {
    let directory = shared_directory(repository)?;
    let mut left = left();
    let Some(mut known) = left.remove(&directory) else { return Ok(Vec::new()) };
    if let Some(next) = known.keys().nth(MAX_LEFT_FILES_PER_ANSWER).cloned() {
        left.insert(directory, known.split_off(&next));
    }
    Ok(known.into_values().collect())
}

pub(crate) fn receive_part(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    blob_oid: &str,
    part: LfsPart,
) -> Result<bool> {
    let refused = |reason| Error::LfsDownload { host: None, reason };
    let bytes = STANDARD
        .decode(part.bytes_base64)
        .map_err(|_| refused(LfsDownloadRefusal::ContentMismatch))?;
    if bytes.len() > MAX_LFS_PART_BYTES {
        return Err(refused(LfsDownloadRefusal::TooLarge));
    }
    let is_complete = git_engine::receive_lfs_part(repo_path, blob_oid, part.offset, &bytes)?;
    if is_complete {
        git_engine::fill_stored_lfs_object(repo_path, environment, blob_oid)?;
    }
    Ok(is_complete)
}

pub fn abandon_upload(repo_path: &str, blob_oid: &str) {
    if let Err(error) = git_engine::abandon_lfs_upload(repo_path, blob_oid) {
        tracing::warn!(%error, repo_path, "an unfinished Git LFS upload was left behind");
    }
}

pub fn remove_unfinished_uploads(repository: &Path) -> Result<()> {
    let repo_path = repository
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: repository.to_owned() })?;
    if let Err(error) = git_engine::remove_lfs_uploads(repo_path) {
        tracing::warn!(%error, repo_path, "unfinished Git LFS uploads were left behind");
    }
    Ok(())
}

pub fn listen_for_remote_left_files(listener: Listener) -> Result<()> {
    LISTENER.set(listener).map_err(|_| Error::Validation { reason: LISTENER_SET.to_owned() })
}

pub async fn left_files_of(host: &impl LfsHost) -> Result<Vec<LeftLfsFile>> {
    let mut files = Vec::new();
    while files.len() < MAX_LEFT_FILES {
        let named = host.read(ReadOperation::LfsFilesLeft {}).await?.into_lfs_files_left()?;
        let is_last = named.len() < MAX_LEFT_FILES_PER_ANSWER;
        if named.len() > MAX_LEFT_FILES_PER_ANSWER
            || named.iter().any(|file| file.path.len() > MAX_LEFT_PATH_BYTES)
        {
            return Err(Error::Validation { reason: INVALID_ANSWER.to_owned() });
        }
        files.extend(named);
        if is_last {
            break;
        }
    }
    Ok(files)
}

pub struct SessionHost {
    pub session: Arc<DashboardSession>,
    pub path: PathBuf,
}

impl LfsHost for SessionHost {
    async fn read(&self, operation: ReadOperation) -> Result<ReadResult> {
        self.session.read(self.path.clone(), operation).await
    }

    async fn mutate(&self, operation: MutationOperation) -> Result<MutationResult> {
        self.session.mutate(self.path.clone(), operation).await
    }
}

struct ReopenedHost {
    reopen: Arc<RemoteReopen>,
    endpoint: String,
}

impl LfsHost for ReopenedHost {
    async fn read(&self, operation: ReadOperation) -> Result<ReadResult> {
        self.reopen.read(self.endpoint.clone(), operation, JobLane::Background).await
    }

    async fn mutate(&self, operation: MutationOperation) -> Result<MutationResult> {
        self.reopen.mutate(self.endpoint.clone(), operation).await
    }
}

pub(crate) fn ask_for_left_files(reopen: &Arc<RemoteReopen>, endpoint: String, named: LeftFiles) {
    let Some(listener) = LISTENER.get() else { return };
    let host = ReopenedHost { reopen: Arc::clone(reopen), endpoint };
    tokio::spawn(async move {
        match left_files_of(&host).await {
            Ok(mut files) => {
                if named == LeftFiles::Failed {
                    files.retain(|file| file.reason.is_some());
                }
                if !files.is_empty() {
                    listener(host.endpoint, files);
                }
            }
            Err(error) => tracing::debug!(%error, "the host did not name its Git LFS files"),
        }
    });
}
