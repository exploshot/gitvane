use std::path::{Path, PathBuf};

use diesel::prelude::*;
use shared_errors::Result;

use crate::secure_fs::{create_private_file, restrict_existing_file, restrict_optional_file};
use crate::sql::connection::establish;
use crate::sql::migrate::apply_migrations;

pub const SQL_DATABASE_FILE_NAME: &str = "state.sqlite3";
pub const WAL_SIDECAR_SUFFIX: &str = "-wal";
pub const SHM_SIDECAR_SUFFIX: &str = "-shm";

pub fn sql_database_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(SQL_DATABASE_FILE_NAME)
}

pub fn open_migrated(path: &Path) -> Result<SqliteConnection> {
    create_private_file(path)?;
    let mut connection = establish(path)?;
    restrict_existing_file(path)?;
    restrict_sidecars(path)?;
    apply_migrations(&mut connection)?;
    restrict_sidecars(path)?;
    Ok(connection)
}

pub(crate) fn restrict_sidecars(path: &Path) -> Result<()> {
    restrict_optional_file(&sidecar_path(path, WAL_SIDECAR_SUFFIX))?;
    restrict_optional_file(&sidecar_path(path, SHM_SIDECAR_SUFFIX))
}

pub fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut rendered = path.as_os_str().to_os_string();
    rendered.push(suffix);
    PathBuf::from(rendered)
}
