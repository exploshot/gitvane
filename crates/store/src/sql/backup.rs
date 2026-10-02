use std::io::Read;
use std::path::{Path, PathBuf};

use shared_errors::Result;

use crate::secure_fs::{
    PrivateStagingFile, create_private_file, create_private_new_file, create_private_staging_file,
    restrict_existing_file,
};
use crate::sql::connection::establish;
use crate::sql::error::{sql_err, sql_failure};
use crate::sql::migrate::ensure_restorable;
use crate::sql::open::{SHM_SIDECAR_SUFFIX, WAL_SIDECAR_SUFFIX, sidecar_path};
use crate::sql::tables::SQL_DATABASE_SUBJECT;

const BACKUP_OPERATION: &str = "sql_database_backup";
const RESTORE_OPERATION: &str = "sql_database_restore";
const STAGE_OPERATION: &str = "sql_database_restore_stage";
const DISCARD_OPERATION: &str = "sql_database_restore_discard";
const RESTORE_STAGING_SUFFIX: &str = "-restore";
const SQLITE_FILE_HEADER_BYTES: usize = 16;
const SQLITE_FILE_HEADER: [u8; SQLITE_FILE_HEADER_BYTES] = *b"SQLite format 3\0";
const ABSENT_SOURCE: &str = "restore source does not exist";
const IRREGULAR_SOURCE: &str = "restore source is not a regular file";
const TRUNCATED_SOURCE: &str = "restore source is shorter than a sqlite database header";
const UNRECOGNISED_SOURCE: &str = "restore source does not carry the sqlite file header";
const BACKUP_STAGE_SUFFIX: &str = ".backup-";
const BACKUP_STAGE_RANDOM_BYTES: usize = 16;
const MISSING_STAGE_NAME: &str = "staging source path has no file name";

type BackupProgress = fn(rusqlite::backup::Progress);

pub(crate) fn backup_to(source_path: &Path, destination_path: &Path) -> Result<()> {
    let stage_path = backup_stage_path(source_path)?;
    let mut stage = create_private_staging_file(&stage_path)?;
    let result = backup_and_copy(source_path, &stage_path, destination_path, &mut stage);
    drop(stage);
    remove_optional_file(&stage_path)?;
    result
}

fn backup_and_copy(
    source_path: &Path,
    stage_path: &Path,
    destination_path: &Path,
    stage: &mut crate::secure_fs::PrivateStagingFile,
) -> Result<()> {
    let source = rusqlite::Connection::open(source_path)
        .map_err(sql_err(BACKUP_OPERATION, SQL_DATABASE_SUBJECT))?;
    source
        .backup(rusqlite::MAIN_DB, stage_path, None::<BackupProgress>)
        .map_err(sql_err(BACKUP_OPERATION, SQL_DATABASE_SUBJECT))?;
    stage.validate()?;
    let destination = create_private_new_file(destination_path)?;
    destination.copy_from(stage.file_mut())
}

fn backup_stage_path(source_path: &Path) -> Result<PathBuf> {
    random_stage_path(source_path, BACKUP_STAGE_SUFFIX, BACKUP_OPERATION)
}

fn random_stage_path(path: &Path, suffix: &str, operation: &'static str) -> Result<PathBuf> {
    let mut bytes = [0_u8; BACKUP_STAGE_RANDOM_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|error| sql_failure(operation, SQL_DATABASE_SUBJECT, error.to_string()))?;
    let random_suffix: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut name = path
        .file_name()
        .ok_or_else(|| {
            sql_failure(operation, SQL_DATABASE_SUBJECT, MISSING_STAGE_NAME.to_string())
        })?
        .to_os_string();
    name.push(suffix);
    name.push(random_suffix);
    Ok(path.with_file_name(name))
}

pub(crate) struct RestoreCandidate {
    staged_path: PathBuf,
}

impl RestoreCandidate {
    pub(crate) fn stage(database_path: &Path, source_path: &Path) -> Result<Self> {
        require_sqlite_file(source_path)?;
        let candidate = Self {
            staged_path: random_stage_path(database_path, RESTORE_STAGING_SUFFIX, STAGE_OPERATION)?,
        };
        let stage = create_private_staging_file(&candidate.staged_path)?;
        let result = candidate.copy_and_validate(source_path, &stage);
        drop(stage);
        match result {
            Ok(()) => Ok(candidate),
            Err(error) => {
                candidate.discard()?;
                Err(error)
            }
        }
    }

    pub(crate) fn apply(&self, database_path: &Path) -> Result<()> {
        create_private_file(database_path)?;
        let mut destination = rusqlite::Connection::open(database_path)
            .map_err(sql_err(RESTORE_OPERATION, SQL_DATABASE_SUBJECT))?;
        destination
            .restore(rusqlite::MAIN_DB, &self.staged_path, None::<BackupProgress>)
            .map_err(sql_err(RESTORE_OPERATION, SQL_DATABASE_SUBJECT))?;
        restrict_existing_file(database_path)
    }

    pub(crate) fn discard(self) -> Result<()> {
        self.remove_staged_files()
    }

    fn copy_and_validate(&self, source_path: &Path, stage: &PrivateStagingFile) -> Result<()> {
        let source = rusqlite::Connection::open_with_flags(
            source_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(sql_err(STAGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        source
            .backup(rusqlite::MAIN_DB, &self.staged_path, None::<BackupProgress>)
            .map_err(sql_err(STAGE_OPERATION, SQL_DATABASE_SUBJECT))?;
        stage.validate()?;
        restrict_existing_file(&self.staged_path)?;
        let mut staged = establish(&self.staged_path)?;
        ensure_restorable(&mut staged)
    }

    fn remove_staged_files(&self) -> Result<()> {
        remove_optional_file(&self.staged_path)?;
        remove_optional_file(&sidecar_path(&self.staged_path, WAL_SIDECAR_SUFFIX))?;
        remove_optional_file(&sidecar_path(&self.staged_path, SHM_SIDECAR_SUFFIX))
    }
}

fn require_sqlite_file(path: &Path) -> Result<()> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(sql_failure(
                STAGE_OPERATION,
                SQL_DATABASE_SUBJECT,
                ABSENT_SOURCE.to_string(),
            ));
        }
        Err(error) => return Err(sql_err(STAGE_OPERATION, SQL_DATABASE_SUBJECT)(error)),
    };
    if !metadata.is_file() {
        return Err(sql_failure(
            STAGE_OPERATION,
            SQL_DATABASE_SUBJECT,
            IRREGULAR_SOURCE.to_string(),
        ));
    }
    if metadata.len() < SQLITE_FILE_HEADER_BYTES as u64 {
        return Err(sql_failure(
            STAGE_OPERATION,
            SQL_DATABASE_SUBJECT,
            TRUNCATED_SOURCE.to_string(),
        ));
    }
    let mut header = [0u8; SQLITE_FILE_HEADER_BYTES];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(sql_err(STAGE_OPERATION, SQL_DATABASE_SUBJECT))?;
    if header != SQLITE_FILE_HEADER {
        return Err(sql_failure(
            STAGE_OPERATION,
            SQL_DATABASE_SUBJECT,
            UNRECOGNISED_SOURCE.to_string(),
        ));
    }
    Ok(())
}

fn remove_optional_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(sql_err(DISCARD_OPERATION, SQL_DATABASE_SUBJECT)(error)),
    }
}
