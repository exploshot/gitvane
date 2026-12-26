use std::collections::{BTreeMap, BTreeSet};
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
const MAX_LEFT_TEXT_BYTES: usize = 3 * 4096;
const MAX_LEFT_ID_BYTES: usize = 64;
const MAX_LEFT_BYTES: usize = 32 * 1024 * 1024;
const LISTENER_SET: &str = "the Git LFS file listener is set already";
const INVALID_ANSWER: &str = "the remote computer named its Git LFS files in an unknown form";

type Listener = Box<dyn Fn(String, Result<Vec<LeftLfsFile>>) + Send + Sync>;
type LeftByPath = BTreeMap<String, LeftLfsFile>;

static LEFT: Mutex<BTreeMap<PathBuf, LeftByPath>> = Mutex::new(BTreeMap::new());
static UNSAVED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
static LISTENER: OnceLock<Listener> = OnceLock::new();

pub trait LfsHost {
    fn read(&self, operation: ReadOperation) -> impl Future<Output = Result<ReadResult>>;
    fn mutate(&self, operation: MutationOperation) -> impl Future<Output = Result<MutationResult>>;
}

fn unsaved() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    match UNSAVED.lock() {
        Ok(unsaved) => unsaved,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn left() -> MutexGuard<'static, BTreeMap<PathBuf, LeftByPath>> {
    match LEFT.lock() {
        Ok(left) => left,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn worktree_directory(repository: &Path) -> Result<PathBuf> {
    let path = repository
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: repository.to_owned() })?;
    let (metadata, _) = git_engine::repository_metadata_with_common_pin(path)?;
    Ok(metadata.gitdir().to_path_buf())
}

pub fn record_left_files(repository: &Path, files: Vec<LeftLfsFile>) -> Result<()> {
    let directory = worktree_directory(repository).inspect_err(|_| {
        unsaved().insert(repository.to_path_buf());
    })?;
    let mut left = left();
    let known = left.entry(directory).or_default();
    for mut file in files {
        if let Some(reason) = &mut file.reason {
            reason.truncate(reason.floor_char_boundary(MAX_LEFT_TEXT_BYTES));
        }
        if known.len() < MAX_LEFT_FILES || known.contains_key(&file.path) {
            known.insert(file.path.clone(), file);
        }
    }
    Ok(())
}

pub(crate) fn take_left_files(repository: &Path, only_failed: bool) -> Result<Vec<LeftLfsFile>> {
    if unsaved().remove(repository) {
        return Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::LeftListNotKept });
    }
    let directory = worktree_directory(repository)?;
    let mut left = left();
    let Some(known) = left.remove(&directory) else { return Ok(Vec::new()) };
    let (mut taken, mut kept): (LeftByPath, LeftByPath) =
        known.into_iter().partition(|(_, file)| !only_failed || file.reason.is_some());
    if let Some(next) = taken.keys().nth(MAX_LEFT_FILES_PER_ANSWER).cloned() {
        kept.append(&mut taken.split_off(&next));
    }
    if !kept.is_empty() {
        left.insert(directory, kept);
    }
    Ok(taken.into_values().collect())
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

pub fn retire_unfinished_uploads(repository: &Path) -> Result<()> {
    let repo_path = repository
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: repository.to_owned() })?;
    if let Err(error) = git_engine::retire_lfs_uploads(repo_path) {
        tracing::warn!(%error, repo_path, "unfinished Git LFS uploads were left behind");
    }
    Ok(())
}

pub fn listen_for_remote_left_files(listener: Listener) -> Result<()> {
    LISTENER.set(listener).map_err(|_| Error::Validation { reason: LISTENER_SET.to_owned() })
}

fn text_bytes(file: &LeftLfsFile) -> Option<usize> {
    let LeftLfsFile { path, blob_oid, oid, size: _, reason } = file;
    let texts = [Some(path), reason.as_ref()].into_iter().flatten();
    let ids = [blob_oid, oid];
    let is_bounded = texts.clone().all(|text| text.len() <= MAX_LEFT_TEXT_BYTES)
        && ids.iter().all(|id| id.len() <= MAX_LEFT_ID_BYTES);
    is_bounded.then(|| texts.chain(ids).map(String::len).sum())
}

pub async fn left_files_of(host: &impl LfsHost, only_failed: bool) -> Result<Vec<LeftLfsFile>> {
    let invalid = || Error::Validation { reason: INVALID_ANSWER.to_owned() };
    let (mut files, mut bytes) = (Vec::new(), 0);
    while files.len() < MAX_LEFT_FILES && bytes < MAX_LEFT_BYTES {
        let operation = ReadOperation::LfsFilesLeft { only_failed };
        let named = host.read(operation).await?.into_lfs_files_left()?;
        let is_last = named.len() < MAX_LEFT_FILES_PER_ANSWER;
        if named.len() > MAX_LEFT_FILES_PER_ANSWER {
            return Err(invalid());
        }
        for file in &named {
            bytes += text_bytes(file).ok_or_else(invalid)?;
        }
        files.extend(named.into_iter().filter(|file| !only_failed || file.reason.is_some()));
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

fn is_list_not_kept(error: &Error) -> bool {
    let not_kept = Error::LfsDownload { host: None, reason: LfsDownloadRefusal::LeftListNotKept };
    error.code() == not_kept.code()
}

pub(crate) fn ask_for_left_files(reopen: &Arc<RemoteReopen>, endpoint: String, only_failed: bool) {
    let Some(listener) = LISTENER.get() else { return };
    let host = ReopenedHost { reopen: Arc::clone(reopen), endpoint };
    tokio::spawn(async move {
        match left_files_of(&host, only_failed).await {
            Ok(files) if files.is_empty() => {}
            Ok(files) => listener(host.endpoint, Ok(files)),
            Err(error) if is_list_not_kept(&error) => listener(host.endpoint, Err(error)),
            Err(error) => tracing::debug!(%error, "the host did not name its Git LFS files"),
        }
    });
}
