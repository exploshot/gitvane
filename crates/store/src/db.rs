use std::fmt::Display;
use std::path::Path;

use redb::{Database, ReadableTable, TableHandle, WriteTransaction};
use shared_errors::Error;

use crate::schema::{COMMIT_GRAPH_CACHE_TABLE, META_TABLE, SCHEMA_VERSION, SCHEMA_VERSION_KEY};

pub type StoreHandle = Database;

const STORE_FILE_NAME: &str = "state.redb";
const LIST_TABLES_OPERATION: &str = "list_tables";
const MISSING_SCHEMA_OPERATION: &str = "missing_schema_version";
const MISSING_SCHEMA_DETAIL: &str =
    "nonempty store has no schema version; recovery requires review";

pub fn open_app_store(app_data_dir: &Path) -> Result<StoreHandle, Error> {
    std::fs::create_dir_all(app_data_dir)
        .map_err(store_err("create_directory", META_TABLE.name()))?;
    open_or_create(&app_data_dir.join(STORE_FILE_NAME))
}

pub fn open_or_create(path: &Path) -> Result<StoreHandle, Error> {
    let database = Database::create(path).map_err(store_err("create", META_TABLE.name()))?;
    ensure_schema_version(&database)?;
    Ok(database)
}

fn ensure_schema_version(database: &Database) -> Result<(), Error> {
    let write_txn = database.begin_write().map_err(store_err("begin_write", META_TABLE.name()))?;

    let existing_tables = write_txn
        .list_tables()
        .map_err(store_err(LIST_TABLES_OPERATION, META_TABLE.name()))?
        .count()
        + write_txn
            .list_multimap_tables()
            .map_err(store_err(LIST_TABLES_OPERATION, META_TABLE.name()))?
            .count();

    let version_found = {
        let table =
            write_txn.open_table(META_TABLE).map_err(store_err("open_table", META_TABLE.name()))?;
        let version = table
            .get(SCHEMA_VERSION_KEY)
            .map_err(store_err("get", META_TABLE.name()))?
            .map(|guard| guard.value());
        version
    };

    match version_found {
        None if existing_tables == 0 => set_schema_version(&write_txn, SCHEMA_VERSION)?,
        None => {
            return Err(Error::Store {
                operation: MISSING_SCHEMA_OPERATION,
                table: META_TABLE.name().to_string(),
                detail: MISSING_SCHEMA_DETAIL.to_string(),
            });
        }
        Some(found) if found == SCHEMA_VERSION => {}
        Some(found) => migrate(&write_txn, found, SCHEMA_VERSION)?,
    }

    write_txn
        .open_table(COMMIT_GRAPH_CACHE_TABLE)
        .map_err(store_err("open_table", COMMIT_GRAPH_CACHE_TABLE.name()))?;

    write_txn.commit().map_err(store_err("commit", META_TABLE.name()))?;
    Ok(())
}

fn migrate(write_txn: &WriteTransaction, from: u32, to: u32) -> Result<(), Error> {
    match (from, to) {
        (found, expected) if found == expected => Ok(()),
        (1, 2) => {
            let removed = write_txn
                .delete_table(COMMIT_GRAPH_CACHE_TABLE)
                .map_err(store_err("delete_table", COMMIT_GRAPH_CACHE_TABLE.name()))?;
            if !removed {
                return Err(Error::Store {
                    operation: "delete_table",
                    table: COMMIT_GRAPH_CACHE_TABLE.name().to_string(),
                    detail: "commit graph cache table is missing for schema migration".to_string(),
                });
            }
            write_txn
                .open_table(COMMIT_GRAPH_CACHE_TABLE)
                .map_err(store_err("open_table", COMMIT_GRAPH_CACHE_TABLE.name()))?;
            set_schema_version(write_txn, to)
        }
        (found, expected) => {
            Err(Error::Migration { version_found: found, version_expected: expected })
        }
    }
}

fn set_schema_version(write_txn: &WriteTransaction, version: u32) -> Result<(), Error> {
    let mut table =
        write_txn.open_table(META_TABLE).map_err(store_err("open_table", META_TABLE.name()))?;
    table.insert(SCHEMA_VERSION_KEY, version).map_err(store_err("insert", META_TABLE.name()))?;
    Ok(())
}

fn store_err<E: Display>(operation: &'static str, table: &str) -> impl FnOnce(E) -> Error {
    let table = table.to_string();
    move |err| Error::Store { operation, table, detail: err.to_string() }
}
