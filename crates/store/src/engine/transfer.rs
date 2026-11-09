use std::{
    fs::{File, remove_file},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::Path,
};

use redb::{
    ConcurrencyMode, Database, ReadableDatabase, ReadableTable, ReadableTableMetadata,
    backends::FileBackend,
};
use shared_errors::Error;

use super::{
    format::{ENGINE_FORMAT, refuse_network_filesystem, stored_format},
    keyspace::MAX_RECORD_BYTES,
    table::{ENGINE_RECORDS, ENGINE_SUBJECT},
};
use crate::error::{store_err, store_failure};

pub const EXPORT_MAGIC: &[u8; 8] = b"GVSTORE\0";
pub const EXPORT_FORMAT: u32 = 1;
const RECORD_TOO_LARGE: &str = "record exceeds size limit";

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

fn with_new_file(
    destination: &Path,
    operation: &'static str,
    fill: impl FnOnce(File) -> Result<(), Error>,
) -> Result<(), Error> {
    let file = File::create_new(destination).map_err(store_err(operation, ENGINE_SUBJECT))?;
    let outcome = fill(file);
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
    with_new_file(destination, "export", |file| write_records(file, &table, format))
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
    for (found, expected) in [(export_format, EXPORT_FORMAT), (engine_format, ENGINE_FORMAT)] {
        if found != expected {
            return Err(Error::Migration { version_found: found, version_expected: expected });
        }
    }
    Ok(u64::from_be_bytes(read_array(reader)?))
}

fn insert_records(mut reader: impl BufRead, count: u64, file: File) -> Result<(), Error> {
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
        for _ in 0..count {
            let key = read_chunk(&mut reader)?;
            let value = read_chunk(&mut reader)?;
            table
                .insert(key.as_slice(), value.as_slice())
                .map_err(store_err("insert", ENGINE_SUBJECT))?;
        }
    }
    if !reader.fill_buf().map_err(store_err("import", ENGINE_SUBJECT))?.is_empty() {
        return Err(store_failure("import", ENGINE_SUBJECT, "trailing bytes after records"));
    }
    transaction.commit().map_err(store_err("commit", ENGINE_SUBJECT))?;
    database.close().map_err(store_err("close", ENGINE_SUBJECT))
}

pub(super) fn import(source: &Path, destination: &Path) -> Result<(), Error> {
    refuse_network_filesystem(destination)?;
    let mut reader =
        BufReader::new(File::open(source).map_err(store_err("import", ENGINE_SUBJECT))?);
    let count = read_header(&mut reader)?;
    with_new_file(destination, "import", |file| insert_records(reader, count, file))
}
