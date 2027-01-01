#[cfg(unix)]
use std::fs::File;
#[cfg(unix)]
use std::io::{Read, Seek, SeekFrom, Write};

use shared_errors::Result;

use crate::SqlStore;
#[cfg(unix)]
use crate::error::store_err;
use crate::error::store_failure;

const VERSION_OPERATION: &str = "tracker_preview_version";
const VERSION_TABLE: &str = "tracker_preview_version_v1";
#[cfg(unix)]
const CREDENTIAL_NAMESPACE: &str = "-tracker-preview-credentials-v1-";
#[cfg(unix)]
const DATA_NAMESPACE: &str = "-tracker-preview-data-v1-";
#[cfg(unix)]
const DATA_OWNER: &str = "tracker-metadata";
#[cfg(unix)]
const ENCODING_VERSION: u8 = 1;
#[cfg(unix)]
const VERSION_RECORD_BYTES: usize = 1 + std::mem::size_of::<u64>();
#[cfg(unix)]
const INVALID_VERSION: &str = "invalid tracker preview version record";
#[cfg(unix)]
const VERSION_EXHAUSTED: &str = "tracker preview version exhausted";
#[cfg(not(unix))]
const UNSUPPORTED_PLATFORM: &str = "tracker preview version locking requires Unix";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrackerPreviewVersion {
    credentials: u64,
    data: u64,
}

impl TrackerPreviewVersion {
    pub(crate) fn key_bytes(self) -> [u8; 2 * std::mem::size_of::<u64>()] {
        let mut bytes = [0; 2 * std::mem::size_of::<u64>()];
        bytes[..std::mem::size_of::<u64>()].copy_from_slice(&self.credentials.to_le_bytes());
        bytes[std::mem::size_of::<u64>()..].copy_from_slice(&self.data.to_le_bytes());
        bytes
    }
}

#[cfg(unix)]
struct VersionLock(File);

#[cfg(unix)]
impl Drop for VersionLock {
    fn drop(&mut self) {
        let _ = rustix::fs::flock(&self.0, rustix::fs::FlockOperation::Unlock);
    }
}

#[must_use]
pub struct TrackerCredentialUpdate {
    #[cfg(unix)]
    _lock: VersionLock,
}

pub(crate) struct TrackerDataUpdate {
    #[cfg(unix)]
    _lock: VersionLock,
}

#[cfg(unix)]
pub fn tracker_preview_version(
    store: &SqlStore,
    connection_id: &str,
) -> Result<Option<TrackerPreviewVersion>> {
    Ok(lock_version(store.database_path(), connection_id)?.map(|(version, _, _)| version))
}

#[cfg(unix)]
pub(crate) fn lock_version(
    path: &std::path::Path,
    connection_id: &str,
) -> Result<Option<(TrackerPreviewVersion, File, File)>> {
    crate::issue_tracker::validate_id(connection_id)?;
    let Some(mut credentials) = try_shared(path, connection_id, CREDENTIAL_NAMESPACE)? else {
        return Ok(None);
    };
    let Some(mut data) = try_shared(path, DATA_OWNER, DATA_NAMESPACE)? else {
        return Ok(None);
    };
    let version = TrackerPreviewVersion {
        credentials: read_version(&mut credentials)?,
        data: read_version(&mut data)?,
    };
    Ok(Some((version, credentials, data)))
}

#[cfg(not(unix))]
pub fn tracker_preview_version(_: &SqlStore, _: &str) -> Result<Option<TrackerPreviewVersion>> {
    Err(store_failure(VERSION_OPERATION, VERSION_TABLE, UNSUPPORTED_PLATFORM))
}

#[cfg(unix)]
pub fn begin_tracker_credential_update(
    store: &SqlStore,
    connection_id: &str,
) -> Result<TrackerCredentialUpdate> {
    credential_update(store, connection_id, false)
}

#[cfg(unix)]
pub fn begin_tracker_removal_update(
    store: &SqlStore,
    connection_id: &str,
) -> Result<TrackerCredentialUpdate> {
    crate::issue_tracker::validate_id(connection_id)?;
    crate::jira_triage::refuse_pending_queue(&store.durable().snapshot()?, connection_id)?;
    begin_update(store, connection_id, CREDENTIAL_NAMESPACE)
        .map(|lock| TrackerCredentialUpdate { _lock: lock })
}

#[cfg(not(unix))]
pub fn begin_tracker_removal_update(_: &SqlStore, _: &str) -> Result<TrackerCredentialUpdate> {
    Err(store_failure(VERSION_OPERATION, VERSION_TABLE, UNSUPPORTED_PLATFORM))
}

#[cfg(unix)]
pub fn renew_jira_credentials(
    store: &SqlStore,
    connection_id: &str,
) -> Result<TrackerCredentialUpdate> {
    credential_update(store, connection_id, true)
}

#[cfg(not(unix))]
pub fn renew_jira_credentials(
    store: &SqlStore,
    connection_id: &str,
) -> Result<TrackerCredentialUpdate> {
    begin_tracker_credential_update(store, connection_id)
}

#[cfg(unix)]
fn credential_update(
    store: &SqlStore,
    connection_id: &str,
    renew: bool,
) -> Result<TrackerCredentialUpdate> {
    let lock = begin_update(store, connection_id, CREDENTIAL_NAMESPACE)?;
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = crate::engine::WriteSet::new();
        if renew {
            crate::jira_triage::clear_views(&mut writes, connection_id)?;
        } else {
            crate::jira_triage::clear(snapshot, &mut writes, connection_id)?;
        }
        Ok((writes, ()))
    })?;
    store.purge_issue_cache(connection_id)?;
    Ok(TrackerCredentialUpdate { _lock: lock })
}

#[cfg(not(unix))]
pub fn begin_tracker_credential_update(_: &SqlStore, _: &str) -> Result<TrackerCredentialUpdate> {
    Err(store_failure(VERSION_OPERATION, VERSION_TABLE, UNSUPPORTED_PLATFORM))
}

#[cfg(unix)]
pub(crate) fn begin_data_update(
    store: &SqlStore,
    connection_id: &str,
) -> Result<TrackerDataUpdate> {
    crate::issue_tracker::validate_id(connection_id)?;
    begin_update(store, DATA_OWNER, DATA_NAMESPACE).map(|lock| TrackerDataUpdate { _lock: lock })
}

#[cfg(not(unix))]
pub(crate) fn begin_data_update(_: &SqlStore, _: &str) -> Result<TrackerDataUpdate> {
    Err(store_failure(VERSION_OPERATION, VERSION_TABLE, UNSUPPORTED_PLATFORM))
}

#[cfg(unix)]
fn try_shared(
    path: &std::path::Path,
    connection_id: &str,
    namespace: &str,
) -> Result<Option<File>> {
    use rustix::fs::{FlockOperation, flock};

    let file = crate::sidecar_lock::open(
        path,
        namespace,
        connection_id,
        VERSION_OPERATION,
        VERSION_TABLE,
    )?;
    match flock(&file, FlockOperation::NonBlockingLockShared) {
        Ok(()) => Ok(Some(File::from(file))),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(store_err(VERSION_OPERATION, VERSION_TABLE)(error)),
    }
}

#[cfg(unix)]
fn begin_update(store: &SqlStore, connection_id: &str, namespace: &str) -> Result<VersionLock> {
    crate::issue_tracker::validate_id(connection_id)?;
    let mut lock = VersionLock(File::from(crate::sidecar_lock::acquire(
        store.database_path(),
        namespace,
        connection_id,
        VERSION_OPERATION,
        VERSION_TABLE,
    )?));
    let version = read_version(&mut lock.0)?
        .checked_add(1)
        .ok_or_else(|| store_failure(VERSION_OPERATION, VERSION_TABLE, VERSION_EXHAUSTED))?;
    let mut record = [ENCODING_VERSION; VERSION_RECORD_BYTES];
    record[1..].copy_from_slice(&version.to_le_bytes());
    lock.0.seek(SeekFrom::Start(0)).map_err(store_err(VERSION_OPERATION, VERSION_TABLE))?;
    lock.0.write_all(&record).map_err(store_err(VERSION_OPERATION, VERSION_TABLE))?;
    lock.0.sync_data().map_err(store_err(VERSION_OPERATION, VERSION_TABLE))?;
    Ok(lock)
}

#[cfg(unix)]
fn read_version(file: &mut File) -> Result<u64> {
    let length = file.metadata().map_err(store_err(VERSION_OPERATION, VERSION_TABLE))?.len();
    if length == 0 {
        return Ok(0);
    }
    if length != VERSION_RECORD_BYTES as u64 {
        return Err(store_failure(VERSION_OPERATION, VERSION_TABLE, INVALID_VERSION));
    }
    let mut record = [0; VERSION_RECORD_BYTES];
    file.read_exact(&mut record).map_err(store_err(VERSION_OPERATION, VERSION_TABLE))?;
    if record[0] != ENCODING_VERSION {
        return Err(store_failure(VERSION_OPERATION, VERSION_TABLE, INVALID_VERSION));
    }
    let bytes = record[1..]
        .try_into()
        .map_err(|_| store_failure(VERSION_OPERATION, VERSION_TABLE, INVALID_VERSION))?;
    let version = u64::from_le_bytes(bytes);
    if version == 0 {
        return Err(store_failure(VERSION_OPERATION, VERSION_TABLE, INVALID_VERSION));
    }
    Ok(version)
}
