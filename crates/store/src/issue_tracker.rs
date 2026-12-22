use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use shared_errors::{Error, Result};
use shared_types::{
    MAX_REPOSITORY_ISSUE_PREFIXES, RepositoryIdentity, RepositoryTrackerBinding, TrackerConnection,
};

use crate::SqlStore;
use crate::durable_blob::{self, plain_key};
use crate::engine::{
    RecordKey, RecordVersion, Snapshot, TRACKER_BINDINGS, TRACKER_CONNECTIONS, WriteSet,
};
use crate::error::store_err;
use crate::schema::remote_endpoint_key;
use crate::sql::payload_bytes_of;

pub const TRACKER_ENCODING_VERSION: u8 = 1;
pub const TRACKER_RECORD_BUDGET_BYTES: usize = 16 * 1024;
pub const TRACKER_CONNECTION_LIMIT: u64 = 64;
pub const TRACKER_BINDING_LIMIT: u64 = 4096;
const ID_LIMIT: usize = 64;
const PREFIX_BYTES: usize = 16;
const PATH_LIMIT: usize = 4096;
const IDENTITY_LIMIT: usize = 256;
const KEY_SEPARATOR: char = '|';
const INVALID_CONNECTION: &str = "invalid issue tracker connection";
const INVALID_BINDING: &str = "invalid issue tracker repository binding";
const INVALID_RECORD: &str = "invalid issue tracker stored record";
const LIMIT_REACHED: &str = "issue tracker storage limit reached";
const CONNECTION_MISSING: &str = "issue tracker connection does not exist";
const CONNECTION_ORIGIN_CHANGED: &str = "remove the connection before changing its base URL";
const AMBIGUOUS_PREFIX: &str = "issue prefix is already assigned to another tracker connection";
const REPOSITORY_CHANGED: &str = "repository identity changed during tracker configuration";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BindingRecord {
    repository_identity: String,
    binding: RepositoryTrackerBinding,
}

pub fn validate_tracker_connection(connection: &TrackerConnection) -> Result<()> {
    shared_types::validate_tracker_connection(connection)
        .map_err(|_| invalid(INVALID_CONNECTION))?;
    Ok(())
}

pub(crate) fn validate_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > ID_LIMIT
        || !id.bytes().next().is_some_and(|byte| byte.is_ascii_alphanumeric())
        || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    {
        return Err(invalid(INVALID_CONNECTION));
    }
    Ok(())
}

fn local_path_valid(path: &Path) -> bool {
    path.is_absolute()
        && !path.components().any(|c| matches!(c, Component::CurDir | Component::ParentDir))
}

fn validate_binding(binding: &RepositoryTrackerBinding) -> Result<()> {
    validate_id(&binding.connection_id)?;
    let path = Path::new(&binding.repository_path);
    if binding.repository_path.len() > PATH_LIMIT
        || binding.repository_path.chars().any(char::is_control)
        || !(remote_endpoint_key(path)?.is_some() || local_path_valid(path))
        || binding.prefixes.is_empty()
        || binding.prefixes.len() > MAX_REPOSITORY_ISSUE_PREFIXES
    {
        return Err(invalid(INVALID_BINDING));
    }
    let mut seen = BTreeSet::new();
    for prefix in &binding.prefixes {
        if prefix.len() > PREFIX_BYTES
            || !prefix.bytes().next().is_some_and(|byte| byte.is_ascii_uppercase())
            || !prefix
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
            || !seen.insert(prefix)
        {
            return Err(invalid(INVALID_BINDING));
        }
    }
    Ok(())
}

fn binding_key(identity: &str, connection_id: &str) -> Result<String> {
    if identity.is_empty()
        || identity.len() > IDENTITY_LIMIT
        || !identity.bytes().all(|b| b.is_ascii_graphic() && b != KEY_SEPARATOR as u8)
    {
        return Err(invalid(INVALID_BINDING));
    }
    validate_id(connection_id)?;
    Ok(format!("{identity}{KEY_SEPARATOR}{connection_id}"))
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut bytes = vec![TRACKER_ENCODING_VERSION];
    bytes.extend(serde_json::to_vec(value).map_err(|_| invalid(INVALID_RECORD))?);
    if bytes.len() > TRACKER_RECORD_BUDGET_BYTES {
        return Err(invalid(LIMIT_REACHED));
    }
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    if bytes.len() > TRACKER_RECORD_BUDGET_BYTES || bytes.first() != Some(&TRACKER_ENCODING_VERSION)
    {
        return Err(invalid(INVALID_RECORD));
    }
    serde_json::from_slice(&bytes[1..]).map_err(|_| invalid(INVALID_RECORD))
}

fn decode_connection(key: &str, bytes: &[u8]) -> Result<TrackerConnection> {
    let mut value: TrackerConnection = decode(bytes)?;
    value.base_url = shared_types::validate_tracker_connection(&value)
        .map_err(|_| invalid(INVALID_CONNECTION))?
        .as_str()
        .to_owned();
    if value.connection_id != key {
        return Err(invalid(INVALID_RECORD));
    }
    Ok(value)
}

fn decode_binding(key: &str, bytes: &[u8]) -> Result<BindingRecord> {
    let value: BindingRecord = decode(bytes)?;
    validate_binding(&value.binding)?;
    if binding_key(&value.repository_identity, &value.binding.connection_id)? != key {
        return Err(invalid(INVALID_RECORD));
    }
    Ok(value)
}

fn binding_record_key(identity: &str, connection_id: &str) -> RecordKey {
    RecordKey::new().text(identity).text(connection_id)
}

fn binding_prefix_key(identity: &str) -> RecordKey {
    RecordKey::new().text(identity)
}

fn connection_count(snapshot: &Snapshot) -> Result<u64> {
    let count = durable_blob::count(snapshot, &TRACKER_CONNECTIONS, &RecordKey::new())?;
    bounded(count, TRACKER_CONNECTION_LIMIT)?;
    Ok(count)
}

pub(crate) fn stored_connection(
    snapshot: &Snapshot,
    id: &str,
) -> Result<Option<TrackerConnection>> {
    durable_blob::get(snapshot, &TRACKER_CONNECTIONS, &plain_key(id), TRACKER_RECORD_BUDGET_BYTES)?
        .map(|value| decode_connection(id, &value))
        .transpose()
}

fn stored_bindings(
    snapshot: &Snapshot,
    prefix: &RecordKey,
) -> Result<Vec<durable_blob::DurableBlob>> {
    let rows = durable_blob::list(
        snapshot,
        &TRACKER_BINDINGS,
        prefix,
        TRACKER_BINDING_LIMIT.cast_signed() + 1,
        durable_blob::MAX_KEY_BYTES,
        TRACKER_RECORD_BUDGET_BYTES,
    )?;
    bounded(rows.len() as u64, TRACKER_BINDING_LIMIT)?;
    Ok(rows)
}

pub fn get_tracker_connection(store: &SqlStore, id: &str) -> Result<Option<TrackerConnection>> {
    validate_id(id)?;
    let snapshot = store.durable_handle().snapshot()?;
    connection_count(&snapshot)?;
    stored_connection(&snapshot, id)
}

pub fn list_tracker_connections(store: &SqlStore) -> Result<Vec<TrackerConnection>> {
    let snapshot = store.durable_handle().snapshot()?;
    let rows = durable_blob::list(
        &snapshot,
        &TRACKER_CONNECTIONS,
        &RecordKey::new(),
        TRACKER_CONNECTION_LIMIT.cast_signed() + 1,
        durable_blob::MAX_KEY_BYTES,
        TRACKER_RECORD_BUDGET_BYTES,
    )?;
    bounded(rows.len() as u64, TRACKER_CONNECTION_LIMIT)?;
    rows.into_iter().map(|row| decode_connection(&row.key, &row.payload)).collect()
}

pub fn put_tracker_connection(store: &SqlStore, connection: &TrackerConnection) -> Result<()> {
    let mut canonical = connection.clone();
    canonical.base_url = shared_types::validate_tracker_connection(connection)
        .map_err(|_| invalid(INVALID_CONNECTION))?
        .as_str()
        .to_owned();
    let bytes = encode(&canonical)?;
    let connection_id = canonical.connection_id.clone();
    let base_url = canonical.base_url.clone();
    let _preview_update = crate::tracker_preview_version::begin_data_update(store, &connection_id)?;
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&(&base_url, &bytes, &connection_id))?, move || {
        durable.commit_optimistic(|snapshot| {
            let existing = stored_connection(snapshot, &connection_id)?;
            let count = connection_count(snapshot)?;
            match &existing {
                Some(previous) if previous.base_url != base_url => {
                    return Err(invalid(CONNECTION_ORIGIN_CHANGED));
                }
                None if count >= TRACKER_CONNECTION_LIMIT => {
                    return Err(invalid(LIMIT_REACHED));
                }
                _ => {}
            }
            let mut writes = WriteSet::new();
            durable_blob::put(
                &mut writes,
                &TRACKER_CONNECTIONS,
                &plain_key(&connection_id),
                &connection_id,
                &bytes,
                TRACKER_RECORD_BUDGET_BYTES,
            )?;
            Ok((writes, ()))
        })
    })
}

pub fn remove_tracker_connection(store: &SqlStore, id: &str) -> Result<()> {
    validate_id(id)?;
    let _preview_update = crate::tracker_preview_version::begin_data_update(store, id)?;
    let purged = id.to_owned();
    let id = purged.clone();
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&id)?, move || {
        durable.commit_optimistic(|snapshot| {
            connection_count(snapshot)?;
            stored_connection(snapshot, &id)?.ok_or_else(|| invalid(CONNECTION_MISSING))?;
            let mut writes = WriteSet::new();
            for row in stored_bindings(snapshot, &RecordKey::new())? {
                let record = decode_binding(&row.key, &row.payload)?;
                if record.binding.connection_id == id {
                    writes.delete(
                        &TRACKER_BINDINGS,
                        &binding_record_key(&record.repository_identity, &id),
                    )?;
                }
            }
            crate::jira_triage::clear(snapshot, &mut writes, &id)?;
            writes.delete(&TRACKER_CONNECTIONS, &plain_key(&id))?;
            Ok((writes, ()))
        })
    })?;
    store.purge_issue_cache(&purged)
}

struct DirectoryPin {
    identity: RepositoryIdentity,
    path: PathBuf,
    #[cfg(unix)]
    _directory: std::fs::File,
}

#[cfg(unix)]
pub(crate) fn with_repository_key<T>(
    path: &Path,
    work: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
    let repository = PinnedRepository::open(path)?;
    let result = work(&repository.key)?;
    repository.checkpoint()?;
    Ok(result)
}

struct PinnedRepository {
    key: String,
    path: String,
    pin: Option<DirectoryPin>,
}
impl PinnedRepository {
    fn open(path: &Path) -> Result<Self> {
        if let Some(key) = remote_endpoint_key(path)? {
            return Ok(Self { path: key.clone(), key, pin: None });
        }
        let path = std::fs::canonicalize(path)
            .map_err(store_err("canonicalize", TRACKER_BINDINGS.name()))?;
        #[cfg(unix)]
        {
            let (identity, directory) =
                RepositoryIdentity::open_directory(&path).map_err(|_| invalid(INVALID_BINDING))?;
            let path_text =
                path.to_str().map(str::to_owned).ok_or_else(|| invalid(INVALID_BINDING))?;
            Ok(Self {
                key: identity.as_str().to_owned(),
                path: path_text,
                pin: Some(DirectoryPin { identity, path, _directory: directory }),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            Err(invalid("pinned tracker repository identity is unsupported on this platform"))
        }
    }
    fn checkpoint(&self) -> Result<()> {
        let Some(pin) = &self.pin else {
            return Ok(());
        };
        let current = RepositoryIdentity::from_directory(&pin.path)
            .map_err(|_| invalid(REPOSITORY_CHANGED))?;
        if current != pin.identity {
            return Err(invalid(REPOSITORY_CHANGED));
        }
        Ok(())
    }
}

pub fn list_bound_repository_keys(store: &SqlStore) -> Result<BTreeSet<String>> {
    let snapshot = store.durable_handle().snapshot()?;
    stored_bindings(&snapshot, &RecordKey::new())?
        .iter()
        .map(|row| Ok(decode_binding(&row.key, &row.payload)?.repository_identity))
        .collect()
}

pub fn get_repository_tracker_bindings(
    store: &SqlStore,
    repository_path: &Path,
) -> Result<Vec<RepositoryTrackerBinding>> {
    let repository = PinnedRepository::open(repository_path)?;
    let path = repository.path.clone();
    let snapshot = store.durable_handle().snapshot()?;
    connection_count(&snapshot)?;
    let bindings = stored_bindings(&snapshot, &binding_prefix_key(&repository.key))?;
    let mut found = Vec::new();
    let mut prefixes = BTreeSet::new();
    for row in bindings {
        let mut record = decode_binding(&row.key, &row.payload)?;
        stored_connection(&snapshot, &record.binding.connection_id)?
            .ok_or_else(|| invalid(CONNECTION_MISSING))?;
        for configured in &record.binding.prefixes {
            if !prefixes.insert(configured.clone()) {
                return Err(invalid(AMBIGUOUS_PREFIX));
            }
            if prefixes.len() > MAX_REPOSITORY_ISSUE_PREFIXES {
                return Err(invalid(LIMIT_REACHED));
            }
        }
        record.binding.repository_path = path.clone();
        found.push(record.binding);
    }
    repository.checkpoint()?;
    Ok(found)
}

pub fn put_repository_tracker_binding(
    store: &SqlStore,
    binding: &RepositoryTrackerBinding,
) -> Result<()> {
    validate_binding(binding)?;
    let repository = PinnedRepository::open(Path::new(&binding.repository_path))?;
    let mut binding = binding.clone();
    binding.repository_path = repository.path.clone();
    let key = binding_key(&repository.key, &binding.connection_id)?;
    let record = BindingRecord { repository_identity: repository.key.clone(), binding };
    let bytes = encode(&record)?;
    let record_key = binding_record_key(&record.repository_identity, &record.binding.connection_id);
    let prefix = binding_prefix_key(&record.repository_identity);
    let _preview_update =
        crate::tracker_preview_version::begin_data_update(store, &record.binding.connection_id)?;
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&(&bytes, &key))?, move || {
        durable.commit_optimistic(|snapshot| {
            connection_count(snapshot)?;
            stored_connection(snapshot, &record.binding.connection_id)?
                .ok_or_else(|| invalid(CONNECTION_MISSING))?;
            let count = durable_blob::count(snapshot, &TRACKER_BINDINGS, &RecordKey::new())?;
            bounded(count, TRACKER_BINDING_LIMIT)?;
            let existing = snapshot.version(&TRACKER_BINDINGS, &record_key)?;
            if count >= TRACKER_BINDING_LIMIT && existing == RecordVersion::ABSENT {
                return Err(invalid(LIMIT_REACHED));
            }
            let mut prefixes: BTreeSet<_> = record.binding.prefixes.iter().cloned().collect();
            for stored in stored_bindings(snapshot, &prefix)? {
                let other = decode_binding(&stored.key, &stored.payload)?;
                if stored.key != key {
                    for configured in other.binding.prefixes {
                        if !prefixes.insert(configured) {
                            return Err(invalid(AMBIGUOUS_PREFIX));
                        }
                        if prefixes.len() > MAX_REPOSITORY_ISSUE_PREFIXES {
                            return Err(invalid(LIMIT_REACHED));
                        }
                    }
                }
            }
            let mut writes = WriteSet::new();
            durable_blob::put(
                &mut writes,
                &TRACKER_BINDINGS,
                &record_key,
                &key,
                &bytes,
                TRACKER_RECORD_BUDGET_BYTES,
            )?;
            Ok((writes, ()))
        })
    })?;
    repository.checkpoint()?;
    Ok(())
}

pub fn remove_repository_tracker_binding(
    store: &SqlStore,
    repository_path: &Path,
    connection_id: &str,
) -> Result<()> {
    let repository = PinnedRepository::open(repository_path)?;
    let key = binding_key(&repository.key, connection_id)?;
    let record_key = binding_record_key(&repository.key, connection_id);
    let _preview_update = crate::tracker_preview_version::begin_data_update(store, connection_id)?;
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&key)?, move || {
        if !durable.delete_if_present(&TRACKER_BINDINGS, &record_key)? {
            return Err(invalid(INVALID_BINDING));
        }
        Ok(())
    })?;
    repository.checkpoint()?;
    Ok(())
}

fn bounded(count: u64, limit: u64) -> Result<()> {
    if count > limit {
        return Err(invalid(LIMIT_REACHED));
    }
    Ok(())
}
fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
