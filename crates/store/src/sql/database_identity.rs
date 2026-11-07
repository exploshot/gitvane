use std::path::Path;

use shared_errors::Result;

#[cfg(unix)]
use crate::sql::error::{sql_err, sql_failure};
#[cfg(unix)]
use crate::sql::tables::SQL_DATABASE_SUBJECT;

pub const DATABASE_REPLACED: &str = "database file was replaced while this handle was open";
#[cfg(unix)]
const IDENTITY_OPERATION: &str = "sql_database_identity";

#[cfg(unix)]
pub(crate) struct DatabaseWitness {
    file: std::fs::File,
}

#[cfg(not(unix))]
pub(crate) struct DatabaseWitness;

#[cfg(unix)]
impl DatabaseWitness {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        use rustix::fs::{Mode, OFlags, open};

        let descriptor =
            open(path, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
                .map_err(sql_err(IDENTITY_OPERATION, SQL_DATABASE_SUBJECT))?;
        Ok(Self { file: std::fs::File::from(descriptor) })
    }

    pub(crate) fn verify(&self, path: &Path) -> Result<()> {
        use std::os::unix::fs::MetadataExt;

        let held =
            self.file.metadata().map_err(sql_err(IDENTITY_OPERATION, SQL_DATABASE_SUBJECT))?;
        let current = match std::fs::symlink_metadata(path) {
            Ok(current) => current,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(replaced());
            }
            Err(error) => return Err(sql_err(IDENTITY_OPERATION, SQL_DATABASE_SUBJECT)(error)),
        };
        if held.dev() == current.dev() && held.ino() == current.ino() {
            Ok(())
        } else {
            Err(replaced())
        }
    }
}

#[cfg(not(unix))]
impl DatabaseWitness {
    pub(crate) fn open(_: &Path) -> Result<Self> {
        Ok(Self)
    }

    pub(crate) fn verify(&self, _: &Path) -> Result<()> {
        Ok(())
    }
}

#[cfg(unix)]
fn replaced() -> shared_errors::Error {
    sql_failure(IDENTITY_OPERATION, SQL_DATABASE_SUBJECT, DATABASE_REPLACED.to_string())
}
