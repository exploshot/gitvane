#[cfg(unix)]
use std::fs::OpenOptions;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use diesel::Connection as DieselConnection;
use rusqlite::{Connection, OpenFlags};
#[cfg(unix)]
use rustix::fs::{Mode, OFlags, open, openat};
use shared_errors::Error;
use tempfile::NamedTempFile;

use super::{FOREIGN_STACK_TEXT_MAX_BYTES, tool_busy};
use shared_types::ForeignStackTool;

const OPERATION: &str = "stack_interop";
const SQLITE_HEADER_MAGIC: &[u8] = b"SQLite format 3\0";
const SQLITE_WRITE_VERSION_OFFSET: usize = 18;
const SQLITE_READ_VERSION_OFFSET: usize = 19;
const SQLITE_ROLLBACK_JOURNAL_VERSION: u8 = 1;
const SQLITE_WAL_VERSION: u8 = 2;
const SQLITE_HEADER_BYTES: usize = 100;
const BUSY_SIDECAR_SUFFIXES: [&str; 2] = ["-journal", "-wal"];
// see NGG-1951
const TABLE_PRESENT_QUERY: &str =
    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1";
// see NGG-1951
const TABLE_COLUMNS_QUERY: &str = "SELECT name FROM pragma_table_info(?1) ORDER BY cid";
// see NGG-1951
const TABLE_SHAPE_QUERY: &str =
    "SELECT name, type, \"notnull\", pk FROM pragma_table_info(?1) ORDER BY cid";
const NOT_REGULAR_FILE_REASON: &str = "foreign stack metadata is not a regular file";
const OVERSIZED_REASON: &str = "foreign stack metadata exceeds its size bound";
#[cfg(not(unix))]
const NOFOLLOW_UNAVAILABLE_REASON: &str =
    "foreign stack metadata cannot be opened without following symlinks";
const NOT_SQLITE_REASON: &str = "foreign stack database is not an SQLite 3 file";
const DATABASE_REASON: &str = "foreign stack database could not be read";
const TEXT_BOUND_REASON: &str = "foreign stack text field exceeds its length bound";

pub(crate) struct TableColumn {
    pub(crate) name: String,
    pub(crate) declared_type: String,
    pub(crate) not_null: bool,
    pub(crate) primary_key_position: i64,
}

pub(crate) struct DatabaseCopy {
    pub(crate) connection: Connection,
    _file: NamedTempFile,
}

impl DatabaseCopy {
    pub(crate) fn diesel_connection(&self) -> Result<diesel::SqliteConnection, Error> {
        let path = self
            ._file
            .path()
            .to_str()
            .ok_or_else(|| Error::Validation { reason: DATABASE_REASON.to_string() })?;
        diesel::SqliteConnection::establish(path).map_err(diesel_err)
    }
}

pub(crate) fn entry_present(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(repo_err(path, &err)),
    }
}

pub(crate) fn non_empty_entry_present(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(!metadata.is_file() || metadata.len() > 0),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(repo_err(path, &err)),
    }
}

pub(crate) fn ensure_idle(database_path: &Path, tool: ForeignStackTool) -> Result<(), Error> {
    for suffix in BUSY_SIDECAR_SUFFIXES {
        let mut name = database_path.as_os_str().to_os_string();
        name.push(suffix);
        if non_empty_entry_present(&PathBuf::from(name))? {
            return Err(tool_busy(tool));
        }
    }
    Ok(())
}

pub(crate) fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, Error> {
    let file = open_metadata_file(path)?;
    read_bounded_file(file, path, max_bytes)
}

#[cfg(unix)]
pub(crate) fn read_bounded_beneath(
    root: &Path,
    relative: &Path,
    max_bytes: u64,
) -> Result<Vec<u8>, Error> {
    use std::path::Component;

    let path = root.join(relative);
    let mut directory = open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|err| metadata_open_err(root, err))?;
    let parent = relative
        .parent()
        .ok_or_else(|| Error::Validation { reason: NOT_REGULAR_FILE_REASON.to_string() })?;
    for component in parent.components() {
        let name = match component {
            Component::Normal(name) => name,
            Component::CurDir => continue,
            _ => return Err(Error::Validation { reason: NOT_REGULAR_FILE_REASON.to_string() }),
        };
        directory = openat(
            &directory,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|err| metadata_open_err(&path, err))?;
    }
    let name = relative
        .file_name()
        .ok_or_else(|| Error::Validation { reason: NOT_REGULAR_FILE_REASON.to_string() })?;
    let file = openat(
        &directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|err| metadata_open_err(&path, err))?;
    read_bounded_file(File::from(file), &path, max_bytes)
}

#[cfg(not(unix))]
pub(crate) fn read_bounded_beneath(
    _root: &Path,
    _relative: &Path,
    _max_bytes: u64,
) -> Result<Vec<u8>, Error> {
    Err(Error::Validation { reason: NOFOLLOW_UNAVAILABLE_REASON.to_string() })
}

fn read_bounded_file(file: File, path: &Path, max_bytes: u64) -> Result<Vec<u8>, Error> {
    let metadata = file.metadata().map_err(|err| repo_err(path, &err))?;
    if !metadata.is_file() {
        return Err(Error::Validation { reason: NOT_REGULAR_FILE_REASON.to_string() });
    }
    if metadata.len() > max_bytes {
        return Err(Error::Validation { reason: OVERSIZED_REASON.to_string() });
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| repo_err(path, &err))?;
    let length = u64::try_from(bytes.len())
        .map_err(|_| Error::Validation { reason: OVERSIZED_REASON.to_string() })?;
    if length > max_bytes {
        return Err(Error::Validation { reason: OVERSIZED_REASON.to_string() });
    }
    Ok(bytes)
}

#[cfg(unix)]
fn metadata_open_err(path: &Path, err: rustix::io::Errno) -> Error {
    if err == rustix::io::Errno::LOOP || err == rustix::io::Errno::NOTDIR {
        Error::Validation { reason: NOT_REGULAR_FILE_REASON.to_string() }
    } else {
        repo_err(path, &std::io::Error::from(err))
    }
}

#[cfg(unix)]
fn open_metadata_file(path: &Path) -> Result<File, Error> {
    match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
    {
        Ok(file) => Ok(file),
        Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
            Err(Error::Validation { reason: NOT_REGULAR_FILE_REASON.to_string() })
        }
        Err(err) => Err(repo_err(path, &err)),
    }
}

#[cfg(not(unix))]
fn open_metadata_file(_path: &Path) -> Result<File, Error> {
    Err(Error::Validation { reason: NOFOLLOW_UNAVAILABLE_REASON.to_string() })
}

pub(crate) fn open_database_copy(mut copy: Vec<u8>) -> Result<DatabaseCopy, Error> {
    if copy.len() < SQLITE_HEADER_BYTES || !copy.starts_with(SQLITE_HEADER_MAGIC) {
        return Err(Error::Validation { reason: NOT_SQLITE_REASON.to_string() });
    }
    for offset in [SQLITE_WRITE_VERSION_OFFSET, SQLITE_READ_VERSION_OFFSET] {
        match copy[offset] {
            SQLITE_ROLLBACK_JOURNAL_VERSION => {}
            SQLITE_WAL_VERSION => copy[offset] = SQLITE_ROLLBACK_JOURNAL_VERSION,
            _ => return Err(Error::Validation { reason: NOT_SQLITE_REASON.to_string() }),
        }
    }
    let mut file = NamedTempFile::new().map_err(|err| temp_err(&err))?;
    file.write_all(&copy).map_err(|err| temp_err(&err))?;
    file.flush().map_err(|err| temp_err(&err))?;
    let connection = Connection::open_with_flags(
        file.path(),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sqlite_err)?;
    Ok(DatabaseCopy { connection, _file: file })
}

pub(crate) fn table_present(connection: &Connection, table: &str) -> Result<bool, Error> {
    let count: i64 =
        connection.query_row(TABLE_PRESENT_QUERY, [table], |row| row.get(0)).map_err(sqlite_err)?;
    Ok(count > 0)
}

pub(crate) fn table_columns(connection: &Connection, table: &str) -> Result<Vec<String>, Error> {
    let mut statement = connection.prepare(TABLE_COLUMNS_QUERY).map_err(sqlite_err)?;
    let rows = statement.query_map([table], |row| row.get::<_, String>(0)).map_err(sqlite_err)?;
    let columns = rows.map(|row| row.map_err(sqlite_err)).collect::<Result<Vec<_>, _>>()?;
    Ok(columns)
}

pub(crate) fn table_shape(connection: &Connection, table: &str) -> Result<Vec<TableColumn>, Error> {
    let mut statement = connection.prepare(TABLE_SHAPE_QUERY).map_err(sqlite_err)?;
    let rows = statement
        .query_map([table], |row| {
            Ok(TableColumn {
                name: row.get(0)?,
                declared_type: row.get(1)?,
                not_null: row.get(2)?,
                primary_key_position: row.get(3)?,
            })
        })
        .map_err(sqlite_err)?;
    let columns = rows.map(|row| row.map_err(sqlite_err)).collect::<Result<Vec<_>, _>>()?;
    Ok(columns)
}

pub(crate) fn sqlite_err(err: rusqlite::Error) -> Error {
    Error::Validation { reason: format!("{DATABASE_REASON}: {err}") }
}

pub(crate) fn diesel_err(err: impl std::fmt::Display) -> Error {
    Error::Validation { reason: format!("{DATABASE_REASON}: {err}") }
}

pub(crate) fn bounded_text(value: String) -> Result<String, Error> {
    if value.len() > FOREIGN_STACK_TEXT_MAX_BYTES {
        return Err(Error::Validation { reason: TEXT_BOUND_REASON.to_string() });
    }
    Ok(value)
}

pub(crate) fn bounded_row_count(count: usize, max: usize, reason: &str) -> Result<(), Error> {
    if count > max {
        return Err(Error::Validation { reason: reason.to_string() });
    }
    Ok(())
}

fn repo_err(path: &Path, err: &std::io::Error) -> Error {
    Error::Repo { operation: OPERATION, path: Some(path.to_path_buf()), detail: err.to_string() }
}

fn temp_err(err: &std::io::Error) -> Error {
    Error::Repo { operation: OPERATION, path: None, detail: err.to_string() }
}
