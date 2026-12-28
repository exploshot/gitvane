use std::path::Path;

use rustix::fs::{Access, access, statvfs};
use rustix::io::Errno;
use shared_errors::Error;

pub const DATA_FOLDER_MINIMUM_FREE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataFolderFault {
    Full,
    ReadOnly,
    Newer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataFolderState {
    pub writable: bool,
    pub free_bytes: Option<u64>,
}

pub fn existing_folder(folder: &Path) -> Option<&Path> {
    folder.ancestors().find(|path| path.is_dir())
}

pub fn data_folder_fault(folder: &Path, error: &Error) -> Option<DataFolderFault> {
    classify_data_folder(error, read_data_folder(existing_folder(folder)?))
}

pub fn classify_data_folder(error: &Error, state: DataFolderState) -> Option<DataFolderFault> {
    match error {
        Error::Migration { version_found, version_expected }
            if version_found > version_expected =>
        {
            Some(DataFolderFault::Newer)
        }
        _ if !state.writable => Some(DataFolderFault::ReadOnly),
        _ => state
            .free_bytes
            .filter(|free| *free < DATA_FOLDER_MINIMUM_FREE_BYTES)
            .map(|_| DataFolderFault::Full),
    }
}

fn read_data_folder(folder: &Path) -> DataFolderState {
    let refused = matches!(
        access(folder, Access::WRITE_OK | Access::EXEC_OK),
        Err(Errno::ROFS | Errno::ACCESS | Errno::PERM)
    );
    let free_bytes = match statvfs(folder) {
        Ok(space) => Some(space.f_bavail.saturating_mul(space.f_frsize)),
        Err(error) => {
            tracing::warn!(%error, "the free space of the data folder is unknown");
            None
        }
    };
    DataFolderState { writable: !refused, free_bytes }
}
