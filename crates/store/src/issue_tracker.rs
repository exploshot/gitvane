use std::collections::BTreeSet;
use std::fmt::Display;
use std::path::{Component, Path, PathBuf};

use redb::{Database, ReadableTable, ReadableTableMetadata, TableHandle};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::{RepositoryIdentity, RepositoryTrackerBinding, TrackerConnection};

use crate::schema::{TRACKER_BINDINGS_TABLE, TRACKER_CONNECTIONS_TABLE};

pub const TRACKER_ENCODING_VERSION: u8 = 1;
pub const TRACKER_RECORD_BUDGET_BYTES: usize = 16 * 1024;
pub const TRACKER_CONNECTION_LIMIT: u64 = 64;
pub const TRACKER_BINDING_LIMIT: u64 = 4096;
pub const TRACKER_PREFIX_LIMIT: usize = 16;
const ID_LIMIT: usize = 64;
const LABEL_LIMIT: usize = 128;
const URL_LIMIT: usize = 2048;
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
        || binding.prefixes.len() > TRACKER_PREFIX_LIMIT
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

pub fn get_tracker_connection(database: &Database, id: &str) -> Result<Option<TrackerConnection>> {
    validate_id(id)?;
    let read = database.begin_read().map_err(failed("begin_read"))?;
    let table = read.open_table(TRACKER_CONNECTIONS_TABLE).map_err(failed("open_table"))?;
    bounded(table.len().map_err(failed("len"))?, TRACKER_CONNECTION_LIMIT)?;
    let value = table.get(id).map_err(failed("get"))?;
    value.map(|value| decode_connection(id, value.value())).transpose()
}

pub fn list_tracker_connections(database: &Database) -> Result<Vec<TrackerConnection>> {
    let read = database.begin_read().map_err(failed("begin_read"))?;
    let table = read.open_table(TRACKER_CONNECTIONS_TABLE).map_err(failed("open_table"))?;
    bounded(table.len().map_err(failed("len"))?, TRACKER_CONNECTION_LIMIT)?;
    let mut values = Vec::new();
    for row in table.iter().map_err(failed("iter"))? {
        let (key, value) = row.map_err(failed("read"))?;
        values.push(decode_connection(key.value(), value.value())?);
    }
    Ok(values)
}

pub fn put_tracker_connection(database: &Database, connection: &TrackerConnection) -> Result<()> {
    validate_tracker_connection(connection)?;
    let bytes = encode(connection)?;
    let write = database.begin_write().map_err(failed("begin_write"))?;
    {
        let mut table =
            write.open_table(TRACKER_CONNECTIONS_TABLE).map_err(failed("open_table"))?;
        let existing = table
            .get(connection.connection_id.as_str())
            .map_err(failed("get"))?
            .map(|value| decode_connection(&connection.connection_id, value.value()))
            .transpose()?;
        let count = table.len().map_err(failed("len"))?;
        bounded(count, TRACKER_CONNECTION_LIMIT)?;
        match existing {
            Some(previous) if previous.base_url != connection.base_url => {
                return Err(invalid(CONNECTION_ORIGIN_CHANGED))
            }
            None if count >= TRACKER_CONNECTION_LIMIT => return Err(invalid(LIMIT_REACHED)),
            _ => {}
        }
        table
            .insert(connection.connection_id.as_str(), bytes.as_slice())
            .map_err(failed("insert"))?;
    }
    write.commit().map_err(failed("commit"))
}

pub fn remove_tracker_connection(database: &Database, id: &str) -> Result<()> {
    validate_id(id)?;
    let write = database.begin_write().map_err(failed("begin_write"))?;
    {
        let mut connections =
            write.open_table(TRACKER_CONNECTIONS_TABLE).map_err(failed("open_table"))?;
        bounded(connections.len().map_err(failed("len"))?, TRACKER_CONNECTION_LIMIT)?;
        {
            let value = connections
                .get(id)
                .map_err(failed("get"))?
                .ok_or_else(|| invalid(CONNECTION_MISSING))?;
            decode_connection(id, value.value())?;
        }
        let mut bindings =
            write.open_table(TRACKER_BINDINGS_TABLE).map_err(binding_failed("open_table"))?;
        bounded(bindings.len().map_err(binding_failed("len"))?, TRACKER_BINDING_LIMIT)?;
        let mut removing = Vec::new();
        for row in bindings.iter().map_err(binding_failed("iter"))? {
            let (key, value) = row.map_err(binding_failed("read"))?;
            if decode_binding(key.value(), value.value())?.binding.connection_id == id {
                removing.push(key.value().to_owned());
            }
        }
        for key in removing {
            bindings.remove(key.as_str()).map_err(binding_failed("remove"))?;
        }
        connections.remove(id).map_err(failed("remove"))?;
    }
    write.commit().map_err(failed("commit"))
}

struct PinnedRepository {
    identity: RepositoryIdentity,
    path: PathBuf,
    #[cfg(unix)]
    _directory: std::fs::File,
}
impl PinnedRepository {
    fn open(path: &Path) -> Result<Self> {
        let path = std::fs::canonicalize(path).map_err(binding_failed("canonicalize"))?;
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
    database: &Database,
    repository_path: &Path,
) -> Result<Vec<RepositoryTrackerBinding>> {
    let repository = PinnedRepository::open(repository_path)?;
    let read = database.begin_read().map_err(binding_failed("begin_read"))?;
    let bindings = read.open_table(TRACKER_BINDINGS_TABLE).map_err(binding_failed("open_table"))?;
    let connections =
        read.open_table(TRACKER_CONNECTIONS_TABLE).map_err(binding_failed("open_table"))?;
    bounded(bindings.len().map_err(binding_failed("len"))?, TRACKER_BINDING_LIMIT)?;
    let prefix = format!("{}{KEY_SEPARATOR}", repository.identity.as_str());
    let mut found = Vec::new();
    let mut prefixes = BTreeSet::new();
    for row in bindings.range(prefix.as_str()..).map_err(binding_failed("range"))? {
        let (key, value) = row.map_err(binding_failed("read"))?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        let mut record = decode_binding(key.value(), value.value())?;
        let id = record.binding.connection_id.as_str();
        let connection = connections
            .get(id)
            .map_err(binding_failed("get"))?
            .ok_or_else(|| invalid(CONNECTION_MISSING))?;
        decode_connection(id, connection.value())?;
        for configured in &record.binding.prefixes {
            if !prefixes.insert(configured.clone()) {
                return Err(invalid(AMBIGUOUS_PREFIX));
            }
            if prefixes.len() > TRACKER_PREFIX_LIMIT {
                return Err(invalid(LIMIT_REACHED));
            }
        }
        record.binding.repository_path = repository.path_string()?;
        found.push(record.binding);
    }
    repository.checkpoint()?;
    Ok(found)
}

pub fn put_repository_tracker_binding(
    database: &Database,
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
    let write = database.begin_write().map_err(binding_failed("begin_write"))?;
    {
        let connections =
            write.open_table(TRACKER_CONNECTIONS_TABLE).map_err(binding_failed("open_table"))?;
        let id = record.binding.connection_id.as_str();
        let connection = connections
            .get(id)
            .map_err(binding_failed("get"))?
            .ok_or_else(|| invalid(CONNECTION_MISSING))?;
        decode_connection(id, connection.value())?;
        let mut bindings =
            write.open_table(TRACKER_BINDINGS_TABLE).map_err(binding_failed("open_table"))?;
        let count = bindings.len().map_err(binding_failed("len"))?;
        bounded(count, TRACKER_BINDING_LIMIT)?;
        if count >= TRACKER_BINDING_LIMIT
            && bindings.get(key.as_str()).map_err(binding_failed("get"))?.is_none()
        {
            return Err(invalid(LIMIT_REACHED));
        }
        let prefix = format!("{}{KEY_SEPARATOR}", repository.identity.as_str());
        let mut prefixes: BTreeSet<_> = record.binding.prefixes.iter().cloned().collect();
        for row in bindings.range(prefix.as_str()..).map_err(binding_failed("range"))? {
            let (stored, value) = row.map_err(binding_failed("read"))?;
            if !stored.value().starts_with(&prefix) {
                break;
            }
            let other = decode_binding(stored.value(), value.value())?;
            if stored.value() != key {
                for configured in other.binding.prefixes {
                    if !prefixes.insert(configured) {
                        return Err(invalid(AMBIGUOUS_PREFIX));
                    }
                    if prefixes.len() > TRACKER_PREFIX_LIMIT {
                        return Err(invalid(LIMIT_REACHED));
                    }
                }
            }
        }
        repository.checkpoint()?;
        bindings.insert(key.as_str(), bytes.as_slice()).map_err(binding_failed("insert"))?;
    }
    repository.checkpoint()?;
    write.commit().map_err(binding_failed("commit"))
}

pub fn remove_repository_tracker_binding(
    database: &Database,
    repository_path: &Path,
    connection_id: &str,
) -> Result<()> {
    let repository = PinnedRepository::open(repository_path)?;
    let key = binding_key(repository.identity.as_str(), connection_id)?;
    let write = database.begin_write().map_err(binding_failed("begin_write"))?;
    {
        let mut table =
            write.open_table(TRACKER_BINDINGS_TABLE).map_err(binding_failed("open_table"))?;
        if table.remove(key.as_str()).map_err(binding_failed("remove"))?.is_none() {
            return Err(invalid(INVALID_BINDING));
        }
    }
    repository.checkpoint()?;
    write.commit().map_err(binding_failed("commit"))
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
fn failed<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: TRACKER_CONNECTIONS_TABLE.name().to_owned(),
        detail: error.to_string(),
    }
}

fn binding_failed<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: TRACKER_BINDINGS_TABLE.name().to_owned(),
        detail: error.to_string(),
    }
}
