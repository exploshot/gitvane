use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use shared_errors::{Error, Result};
use shared_types::{
    MAX_REPOSITORY_ISSUE_PREFIXES, RepositoryIdentity, RepositoryTrackerBinding, TrackerConnection,
    TrackerSource,
};

use crate::SqlStore;
use crate::error::store_err;
use crate::sql::durable_records;
use crate::sql::error::{transaction, write_transaction};
use crate::sql::tables::{DURABLE_TRACKER_BINDINGS_TABLE, DURABLE_TRACKER_CONNECTIONS_TABLE};

pub const TRACKER_ENCODING_VERSION: u8 = 1;
pub const TRACKER_RECORD_BUDGET_BYTES: usize = 16 * 1024;
pub const TRACKER_CONNECTION_LIMIT: u64 = 64;
pub const TRACKER_BINDING_LIMIT: u64 = 4096;
const ID_LIMIT: usize = 64;
const LABEL_LIMIT: usize = 128;
const URL_LIMIT: usize = 2048;
const JIRA_CLOUD_HOST_SUFFIX: &str = ".atlassian.net";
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
const CONNECTION_WRITE_OPERATION: &str = "put_tracker_connection";
const CONNECTION_REMOVE_OPERATION: &str = "remove_tracker_connection";
const BINDINGS_READ_OPERATION: &str = "get_repository_tracker_bindings";
const BINDING_WRITE_OPERATION: &str = "put_repository_tracker_binding";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BindingRecord {
    repository_identity: String,
    binding: RepositoryTrackerBinding,
}

pub fn validate_tracker_connection(connection: &TrackerConnection) -> Result<()> {
    validate_id(&connection.connection_id)?;
    let base = &connection.base_url;
    if connection.label.is_empty()
        || connection.label.len() > LABEL_LIMIT
        || connection.label.trim() != connection.label
        || connection.label.chars().any(char::is_control)
        || base.len() > URL_LIMIT
        || base.contains(['\\', '%'])
    {
        return Err(invalid(INVALID_CONNECTION));
    }
    let url = url::Url::parse(base).map_err(|_| invalid(INVALID_CONNECTION))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.as_str() != base
        || !url.path().ends_with('/')
        || !url.path().bytes().all(|b| b.is_ascii_alphanumeric() || b"/._~-".contains(&b))
        || url.path().split('/').any(|segment| segment == "." || segment == "..")
        || url.path().contains("//")
    {
        return Err(invalid(INVALID_CONNECTION));
    }
    if connection.source == TrackerSource::Jira
        && !url.host_str().is_some_and(|host| host.ends_with(JIRA_CLOUD_HOST_SUFFIX))
    {
        return Err(invalid(INVALID_CONNECTION));
    }
    Ok(())
}

fn validate_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > ID_LIMIT
        || !id.bytes().next().is_some_and(|byte| byte.is_ascii_alphanumeric())
        || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    {
        return Err(invalid(INVALID_CONNECTION));
    }
    Ok(())
}

fn validate_binding(binding: &RepositoryTrackerBinding) -> Result<()> {
    validate_id(&binding.connection_id)?;
    let path = Path::new(&binding.repository_path);
    if binding.repository_path.len() > PATH_LIMIT
        || binding.repository_path.chars().any(char::is_control)
        || !path.is_absolute()
        || path.components().any(|c| matches!(c, Component::CurDir | Component::ParentDir))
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
    let value: TrackerConnection = decode(bytes)?;
    validate_tracker_connection(&value)?;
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

pub(crate) fn validate_legacy_tracker_connection(key: &str, bytes: &[u8]) -> Result<()> {
    decode_connection(key, bytes).map(drop)
}

pub(crate) fn validate_legacy_tracker_binding(key: &str, bytes: &[u8]) -> Result<()> {
    decode_binding(key, bytes).map(drop)
}

pub fn get_tracker_connection(store: &SqlStore, id: &str) -> Result<Option<TrackerConnection>> {
    validate_id(id)?;
    let id = id.to_owned();
    store.call_blocking(move |connection| {
        bounded(
            durable_records::count(connection, DURABLE_TRACKER_CONNECTIONS_TABLE)?,
            TRACKER_CONNECTION_LIMIT,
        )?;
        durable_records::get(connection, DURABLE_TRACKER_CONNECTIONS_TABLE, &id)?
            .map(|value| decode_connection(&id, &value))
            .transpose()
    })
}

pub fn list_tracker_connections(store: &SqlStore) -> Result<Vec<TrackerConnection>> {
    store.call_blocking(|connection| {
        let rows = durable_records::list(connection, DURABLE_TRACKER_CONNECTIONS_TABLE)?;
        bounded(rows.len() as u64, TRACKER_CONNECTION_LIMIT)?;
        rows.into_iter().map(|row| decode_connection(&row.record_key, &row.payload)).collect()
    })
}

pub fn put_tracker_connection(store: &SqlStore, connection: &TrackerConnection) -> Result<()> {
    validate_tracker_connection(connection)?;
    let bytes = encode(connection)?;
    let connection_id = connection.connection_id.clone();
    let base_url = connection.base_url.clone();
    store.call_blocking(move |sql| {
        write_transaction(
            sql,
            CONNECTION_WRITE_OPERATION,
            DURABLE_TRACKER_CONNECTIONS_TABLE,
            |sql| {
                let existing =
                    durable_records::get(sql, DURABLE_TRACKER_CONNECTIONS_TABLE, &connection_id)?
                        .map(|value| decode_connection(&connection_id, &value))
                        .transpose()?;
                let count = durable_records::count(sql, DURABLE_TRACKER_CONNECTIONS_TABLE)?;
                bounded(count, TRACKER_CONNECTION_LIMIT)?;
                match existing {
                    Some(previous) if previous.base_url != base_url => {
                        return Err(invalid(CONNECTION_ORIGIN_CHANGED));
                    }
                    None if count >= TRACKER_CONNECTION_LIMIT => {
                        return Err(invalid(LIMIT_REACHED));
                    }
                    _ => {}
                }
                durable_records::put(sql, DURABLE_TRACKER_CONNECTIONS_TABLE, &connection_id, &bytes)
            },
        )
    })
}

pub fn remove_tracker_connection(store: &SqlStore, id: &str) -> Result<()> {
    validate_id(id)?;
    let id = id.to_owned();
    store.call_blocking(move |sql| {
        write_transaction(
            sql,
            CONNECTION_REMOVE_OPERATION,
            DURABLE_TRACKER_CONNECTIONS_TABLE,
            |sql| {
                bounded(
                    durable_records::count(sql, DURABLE_TRACKER_CONNECTIONS_TABLE)?,
                    TRACKER_CONNECTION_LIMIT,
                )?;
                let value = durable_records::get(sql, DURABLE_TRACKER_CONNECTIONS_TABLE, &id)?
                    .ok_or_else(|| invalid(CONNECTION_MISSING))?;
                decode_connection(&id, &value)?;
                let bindings = durable_records::list(sql, DURABLE_TRACKER_BINDINGS_TABLE)?;
                bounded(bindings.len() as u64, TRACKER_BINDING_LIMIT)?;
                for row in bindings {
                    if decode_binding(&row.record_key, &row.payload)?.binding.connection_id == id {
                        durable_records::remove(
                            sql,
                            DURABLE_TRACKER_BINDINGS_TABLE,
                            &row.record_key,
                        )?;
                    }
                }
                if !durable_records::remove(sql, DURABLE_TRACKER_CONNECTIONS_TABLE, &id)? {
                    return Err(invalid(CONNECTION_MISSING));
                }
                Ok(())
            },
        )
    })
}

struct PinnedRepository {
    identity: RepositoryIdentity,
    path: PathBuf,
    #[cfg(unix)]
    _directory: std::fs::File,
}
impl PinnedRepository {
    fn open(path: &Path) -> Result<Self> {
        let path = std::fs::canonicalize(path)
            .map_err(store_err("canonicalize", DURABLE_TRACKER_BINDINGS_TABLE))?;
        #[cfg(unix)]
        {
            let (identity, directory) =
                RepositoryIdentity::open_directory(&path).map_err(|_| invalid(INVALID_BINDING))?;
            Ok(Self { identity, path, _directory: directory })
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            Err(invalid("pinned tracker repository identity is unsupported on this platform"))
        }
    }
    fn checkpoint(&self) -> Result<()> {
        let current = RepositoryIdentity::from_directory(&self.path)
            .map_err(|_| invalid(REPOSITORY_CHANGED))?;
        if current != self.identity {
            return Err(invalid(REPOSITORY_CHANGED));
        }
        Ok(())
    }
    fn path_string(&self) -> Result<String> {
        self.path.to_str().map(str::to_owned).ok_or_else(|| invalid(INVALID_BINDING))
    }
}

pub fn get_repository_tracker_bindings(
    store: &SqlStore,
    repository_path: &Path,
) -> Result<Vec<RepositoryTrackerBinding>> {
    let repository = PinnedRepository::open(repository_path)?;
    let prefix = format!("{}{KEY_SEPARATOR}", repository.identity.as_str());
    let path = repository.path_string()?;
    let found = store.call_blocking(move |sql| {
        transaction(sql, BINDINGS_READ_OPERATION, DURABLE_TRACKER_BINDINGS_TABLE, |sql| {
            bounded(
                durable_records::count(sql, DURABLE_TRACKER_CONNECTIONS_TABLE)?,
                TRACKER_CONNECTION_LIMIT,
            )?;
            let bindings =
                durable_records::list_prefix(sql, DURABLE_TRACKER_BINDINGS_TABLE, &prefix)?;
            bounded(bindings.len() as u64, TRACKER_BINDING_LIMIT)?;
            let mut found = Vec::new();
            let mut prefixes = BTreeSet::new();
            for row in bindings {
                let mut record = decode_binding(&row.record_key, &row.payload)?;
                let id = record.binding.connection_id.as_str();
                let connection = durable_records::get(sql, DURABLE_TRACKER_CONNECTIONS_TABLE, id)?
                    .ok_or_else(|| invalid(CONNECTION_MISSING))?;
                decode_connection(id, &connection)?;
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
            Ok(found)
        })
    })?;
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
    binding.repository_path = repository.path_string()?;
    let key = binding_key(repository.identity.as_str(), &binding.connection_id)?;
    let record =
        BindingRecord { repository_identity: repository.identity.as_str().to_owned(), binding };
    let bytes = encode(&record)?;
    let prefix = format!("{}{KEY_SEPARATOR}", repository.identity.as_str());
    store.call_blocking(move |sql| {
        write_transaction(sql, BINDING_WRITE_OPERATION, DURABLE_TRACKER_BINDINGS_TABLE, |sql| {
            bounded(
                durable_records::count(sql, DURABLE_TRACKER_CONNECTIONS_TABLE)?,
                TRACKER_CONNECTION_LIMIT,
            )?;
            let id = record.binding.connection_id.as_str();
            let connection = durable_records::get(sql, DURABLE_TRACKER_CONNECTIONS_TABLE, id)?
                .ok_or_else(|| invalid(CONNECTION_MISSING))?;
            decode_connection(id, &connection)?;
            let count = durable_records::count(sql, DURABLE_TRACKER_BINDINGS_TABLE)?;
            bounded(count, TRACKER_BINDING_LIMIT)?;
            if count >= TRACKER_BINDING_LIMIT
                && durable_records::get(sql, DURABLE_TRACKER_BINDINGS_TABLE, &key)?.is_none()
            {
                return Err(invalid(LIMIT_REACHED));
            }
            let mut prefixes: BTreeSet<_> = record.binding.prefixes.iter().cloned().collect();
            for stored in
                durable_records::list_prefix(sql, DURABLE_TRACKER_BINDINGS_TABLE, &prefix)?
            {
                let other = decode_binding(&stored.record_key, &stored.payload)?;
                if stored.record_key != key {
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
            durable_records::put(sql, DURABLE_TRACKER_BINDINGS_TABLE, &key, &bytes)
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
    let key = binding_key(repository.identity.as_str(), connection_id)?;
    store.call_blocking(move |sql| {
        if !durable_records::remove(sql, DURABLE_TRACKER_BINDINGS_TABLE, &key)? {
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
