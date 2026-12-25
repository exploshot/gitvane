use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use shared_errors::{Error, Result};

use crate::dashboard_reopen::RemoteReopen;
use crate::jobs::JobLane;
use crate::reads::ReadOperation;

const MAX_LINES_PER_REPOSITORY: usize = 100;
const LISTENER_SET: &str = "the Git LFS file listener is set already";

type Listener = Box<dyn Fn(Vec<String>) + Send + Sync>;

static LEFT: Mutex<BTreeMap<PathBuf, Vec<String>>> = Mutex::new(BTreeMap::new());
static LISTENER: OnceLock<Listener> = OnceLock::new();

fn left() -> MutexGuard<'static, BTreeMap<PathBuf, Vec<String>>> {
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

pub fn record_left_files(repository: &Path, lines: Vec<String>) -> Result<()> {
    let directory = shared_directory(repository)?;
    let mut left = left();
    let known = left.entry(directory).or_default();
    known.extend(lines);
    known.sort();
    known.dedup();
    known.truncate(MAX_LINES_PER_REPOSITORY);
    Ok(())
}

pub(crate) fn take_left_files(repository: &Path) -> Result<Vec<String>> {
    let directory = shared_directory(repository)?;
    Ok(left().remove(&directory).into_iter().flatten().collect())
}

pub fn listen_for_remote_left_files(listener: Listener) -> Result<()> {
    LISTENER.set(listener).map_err(|_| Error::Validation { reason: LISTENER_SET.to_owned() })
}

pub(crate) fn ask_for_left_files(reopen: &Arc<RemoteReopen>, endpoint: String) {
    let Some(listener) = LISTENER.get() else { return };
    let reopen = Arc::clone(reopen);
    tokio::spawn(async move {
        let answered = reopen
            .read(endpoint, ReadOperation::LfsFilesLeft {}, JobLane::Background)
            .await
            .and_then(|answer| answer.into_lfs_files_left());
        match answered {
            Ok(lines) if lines.is_empty() => {}
            Ok(lines) => listener(lines),
            Err(error) => tracing::debug!(%error, "the host did not name its Git LFS files"),
        }
    });
}
