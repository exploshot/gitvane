use std::{
    fs::{File, OpenOptions, remove_file, rename},
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

use redb::{ConcurrencyMode, Database, ReadableDatabase, ReadableTable, backends::FileBackend};
use shared_errors::Error;

use super::{
    format::{
        ENGINE_FORMAT, MIN_ENGINE_FORMAT, refuse_network_filesystem, stored_format,
        sync_containing_directory,
    },
    keyspace::MAX_RECORD_BYTES,
    registry::{
        AGENT_RUN_CHOICES, AGENT_RUN_FORK_CONFIRMATIONS, AUTOMATIC_REVIEW_DEFAULTS,
        AUTOMATIC_REVIEW_REPOSITORIES, AUTOMATIC_REVIEWS, CONFIRMED_LFS_ADDRESSES,
        CONFIRMED_LORE_HOSTS,
    },
    table::{ENGINE_RECORDS, ENGINE_SUBJECT, EngineTable},
};
use crate::error::{store_err, store_failure};

const IMPORT_DROPPED_PREFIXES: &[&[u8]] = &[
    AGENT_RUN_CHOICES.prefix().bytes,
    AGENT_RUN_FORK_CONFIRMATIONS.prefix().bytes,
    AUTOMATIC_REVIEW_DEFAULTS.prefix().bytes,
    AUTOMATIC_REVIEW_REPOSITORIES.prefix().bytes,
    AUTOMATIC_REVIEWS.prefix().bytes,
    CONFIRMED_LFS_ADDRESSES.prefix().bytes,
    CONFIRMED_LORE_HOSTS.prefix().bytes,
];

fn import_drops_key(key: &[u8]) -> bool {
    IMPORT_DROPPED_PREFIXES.iter().any(|prefix| key.starts_with(prefix))
}

pub const EXPORT_MAGIC: &[u8; 8] = b"GVSTORE\0";
pub const EXPORT_FORMAT: u32 = 1;
const RECORD_TOO_LARGE: &str = "record exceeds size limit";
const STAGING_FILE_MODE: u32 = 0o600;

fn write_chunk(writer: &mut impl Write, bytes: &[u8]) -> Result<(), Error> {
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(store_failure("export", ENGINE_SUBJECT, RECORD_TOO_LARGE));
    }
    let length = u32::try_from(bytes.len()).map_err(store_err("export", ENGINE_SUBJECT))?;
    writer.write_all(&length.to_be_bytes()).map_err(store_err("export", ENGINE_SUBJECT))?;
    writer.write_all(bytes).map_err(store_err("export", ENGINE_SUBJECT))
}

fn read_array<const N: usize>(reader: &mut impl Read) -> Result<[u8; N], Error> {
    let mut bytes = [0_u8; N];
    reader.read_exact(&mut bytes).map_err(store_err("import", ENGINE_SUBJECT))?;
    Ok(bytes)
}

fn read_chunk(reader: &mut impl Read) -> Result<Vec<u8>, Error> {
    let length = usize::try_from(u32::from_be_bytes(read_array(reader)?))
        .map_err(store_err("import", ENGINE_SUBJECT))?;
    if length > MAX_RECORD_BYTES {
        return Err(store_failure("import", ENGINE_SUBJECT, RECORD_TOO_LARGE));
    }
    let mut chunk = vec![0_u8; length];
    reader.read_exact(&mut chunk).map_err(store_err("import", ENGINE_SUBJECT))?;
    Ok(chunk)
}

fn with_file(
    destination: &Path,
    operation: &'static str,
    opened: io::Result<File>,
    fill: impl FnOnce(File) -> Result<(), Error>,
) -> Result<(), Error> {
    let file = opened.map_err(store_err(operation, ENGINE_SUBJECT))?;
    let outcome = fill(file).and_then(|()| sync_containing_directory(destination, operation));
    if outcome.is_err() {
        remove_file(destination).map_err(store_err("cleanup", ENGINE_SUBJECT))?;
    }
    outcome
}

pub(super) fn export(database: &Database, destination: &Path) -> Result<(), Error> {
    let transaction = database.begin_read().map_err(store_err("begin_read", ENGINE_SUBJECT))?;
    let table =
        transaction.open_table(ENGINE_RECORDS).map_err(store_err("open_table", ENGINE_SUBJECT))?;
    let format = stored_format(database)?
        .ok_or_else(|| store_failure("export", ENGINE_SUBJECT, "format version missing"))?;
    with_file(destination, "export", File::create_new(destination), |file| {
        write_records(file, &table, format)
    })
}

pub(super) fn sweep_staging(staging: &Path) -> Result<(), Error> {
    match remove_file(staging) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(store_err("sweep", ENGINE_SUBJECT)(error)),
    }
}

pub(super) fn backup(database: &Database, staging: &Path, destination: &Path) -> Result<(), Error> {
    let transaction = database.begin_read().map_err(store_err("begin_read", ENGINE_SUBJECT))?;
    let source =
        transaction.open_table(ENGINE_RECORDS).map_err(store_err("open_table", ENGINE_SUBJECT))?;
    let staged = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(STAGING_FILE_MODE)
        .open(staging)
        .map_err(store_err("backup", ENGINE_SUBJECT))?;
    let file = staged.try_clone().map_err(store_err("backup", ENGINE_SUBJECT))?;
    write_database(file, |table| {
        for entry in source.iter().map_err(store_err("iter", ENGINE_SUBJECT))? {
            let (key, value) = entry.map_err(store_err("iter", ENGINE_SUBJECT))?;
            table
                .insert(key.value(), value.value())
                .map_err(store_err("insert", ENGINE_SUBJECT))?;
        }
        Ok(())
    })?;
    staged.sync_all().map_err(store_err("backup", ENGINE_SUBJECT))?;
    rename(staging, destination).map_err(store_err("backup", ENGINE_SUBJECT))?;
    sync_containing_directory(destination, "backup")
}

fn write_records(
    file: File,
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    format: u32,
) -> Result<(), Error> {
    let mut writer = BufWriter::new(file);
    let count = table.len().map_err(store_err("len", ENGINE_SUBJECT))?;
    writer.write_all(EXPORT_MAGIC).map_err(store_err("export", ENGINE_SUBJECT))?;
    for header in [EXPORT_FORMAT.to_be_bytes(), format.to_be_bytes()] {
        writer.write_all(&header).map_err(store_err("export", ENGINE_SUBJECT))?;
    }
    writer.write_all(&count.to_be_bytes()).map_err(store_err("export", ENGINE_SUBJECT))?;
    for entry in table.iter().map_err(store_err("iter", ENGINE_SUBJECT))? {
        let (key, value) = entry.map_err(store_err("iter", ENGINE_SUBJECT))?;
        write_chunk(&mut writer, key.value())?;
        write_chunk(&mut writer, value.value())?;
    }
    let file = writer.into_inner().map_err(store_err("export", ENGINE_SUBJECT))?;
    file.sync_all().map_err(store_err("export", ENGINE_SUBJECT))
}

fn read_header(reader: &mut impl Read) -> Result<u64, Error> {
    if &read_array::<8>(reader)? != EXPORT_MAGIC {
        return Err(store_failure("import", ENGINE_SUBJECT, "not a store export"));
    }
    let export_format = u32::from_be_bytes(read_array(reader)?);
    let engine_format = u32::from_be_bytes(read_array(reader)?);
    if export_format != EXPORT_FORMAT {
        return Err(Error::Migration {
            version_found: export_format,
            version_expected: EXPORT_FORMAT,
        });
    }
    if !(MIN_ENGINE_FORMAT..=ENGINE_FORMAT).contains(&engine_format) {
        return Err(Error::Migration {
            version_found: engine_format,
            version_expected: ENGINE_FORMAT,
        });
    }
    Ok(u64::from_be_bytes(read_array(reader)?))
}

fn write_database(
    file: File,
    fill: impl FnOnce(&mut EngineTable<'_>) -> Result<(), Error>,
) -> Result<(), Error> {
    let backend = FileBackend::new(file).map_err(store_err("open", ENGINE_SUBJECT))?;
    let database = Database::builder()
        .set_concurrency_mode(ConcurrencyMode::ExclusiveWriter)
        .create_with_backend(backend)
        .map_err(store_err("open", ENGINE_SUBJECT))?;
    let transaction = database.begin_write().map_err(store_err("begin_write", ENGINE_SUBJECT))?;
    {
        let mut table = transaction
            .open_table(ENGINE_RECORDS)
            .map_err(store_err("open_table", ENGINE_SUBJECT))?;
        fill(&mut table)?;
    }
    transaction.commit().map_err(store_err("commit", ENGINE_SUBJECT))?;
    database.close().map_err(store_err("close", ENGINE_SUBJECT))
}

pub(super) fn import(source: &Path, destination: &Path) -> Result<(), Error> {
    refuse_network_filesystem(destination)?;
    let mut reader =
        BufReader::new(File::open(source).map_err(store_err("import", ENGINE_SUBJECT))?);
    let count = read_header(&mut reader)?;
    with_file(destination, "import", File::create_new(destination), |file| {
        write_database(file, |table| {
            for _ in 0..count {
                let key = read_chunk(&mut reader)?;
                let value = read_chunk(&mut reader)?;
                if import_drops_key(key.as_slice()) {
                    continue;
                }
                table
                    .insert(key.as_slice(), value.as_slice())
                    .map_err(store_err("insert", ENGINE_SUBJECT))?;
            }
            if !reader.fill_buf().map_err(store_err("import", ENGINE_SUBJECT))?.is_empty() {
                return Err(store_failure(
                    "import",
                    ENGINE_SUBJECT,
                    "trailing bytes after records",
                ));
            }
            Ok(())
        })
    })
}
