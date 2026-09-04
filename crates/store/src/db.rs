use std::fmt::Display;
use std::path::Path;

use redb::{Database, ReadableTable, TableHandle};
use shared_errors::Error;

use crate::schema::{META_TABLE, SCHEMA_VERSION, SCHEMA_VERSION_KEY};

pub fn open_or_create(path: &Path) -> Result<Database, Error> {
    let database = Database::create(path).map_err(store_err("create"))?;
    ensure_schema_version(&database)?;
    Ok(database)
}

fn ensure_schema_version(database: &Database) -> Result<(), Error> {
    let write_txn = database.begin_write().map_err(store_err("begin_write"))?;

    {
        let mut table = write_txn.open_table(META_TABLE).map_err(store_err("open_table"))?;

        let version_found =
            table.get(SCHEMA_VERSION_KEY).map_err(store_err("get"))?.map(|guard| guard.value());

        match version_found {
            None => {
                table.insert(SCHEMA_VERSION_KEY, SCHEMA_VERSION).map_err(store_err("insert"))?;
            }
            Some(found) if found == SCHEMA_VERSION => {}
            Some(found) => migrate(found, SCHEMA_VERSION)?,
        }
    }

    write_txn.commit().map_err(store_err("commit"))?;
    Ok(())
}

fn migrate(from: u32, to: u32) -> Result<(), Error> {
    match (from, to) {
        (found, expected) if found == expected => Ok(()),
        (found, expected) => {
            Err(Error::Migration { version_found: found, version_expected: expected })
        }
    }
}

fn store_err<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |err| Error::Store {
        operation,
        table: META_TABLE.name().to_string(),
        detail: err.to_string(),
    }
}
