use std::fs::File;
use std::io::Write;

use rustix::fs::{AtFlags, Mode, OFlags, mkdirat, open, openat, unlinkat};
use rustix::io::Errno;
use shared_errors::{Error, Result};
use shared_types::preview::{
    MAX_PREVIEW_CONFIG_BYTES, PreviewExportOutcome, PreviewRejection, PreviewUnavailable,
};

use crate::repository::open_repository;

const CONFIG_DIRECTORY: &str = ".gitvane";
const CONFIG_FILE: &str = "preview.yaml";
const EXPORT_ERROR: &str = "preview configuration export is unavailable";

fn export_error() -> Error {
    Error::Validation { reason: EXPORT_ERROR.to_owned() }
}

pub fn export_preview_configuration_file(
    repository_path: &str,
    yaml: &str,
) -> Result<PreviewExportOutcome> {
    if yaml.len() > MAX_PREVIEW_CONFIG_BYTES {
        return Ok(PreviewExportOutcome::Rejected(PreviewRejection::ConfigurationTooLarge));
    }
    let repository = open_repository(repository_path)?;
    let root = repository.workdir().ok_or_else(export_error)?;
    let root = match open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(root) => root,
        Err(_) => return Ok(PreviewExportOutcome::Unavailable(PreviewUnavailable::Repository)),
    };
    match mkdirat(&root, CONFIG_DIRECTORY, Mode::RWXU) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(_) => return Ok(PreviewExportOutcome::Unavailable(PreviewUnavailable::Workspace)),
    }
    let directory = match openat(
        &root,
        CONFIG_DIRECTORY,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(directory) => directory,
        Err(Errno::LOOP | Errno::NOTDIR) => {
            return Ok(PreviewExportOutcome::Rejected(PreviewRejection::InvalidPath));
        }
        Err(_) => return Ok(PreviewExportOutcome::Unavailable(PreviewUnavailable::Workspace)),
    };
    let output = match openat(
        &directory,
        CONFIG_FILE,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    ) {
        Ok(output) => output,
        Err(Errno::EXIST) => {
            return Ok(PreviewExportOutcome::Rejected(PreviewRejection::ExportExists));
        }
        Err(_) => return Ok(PreviewExportOutcome::Unavailable(PreviewUnavailable::Workspace)),
    };
    let mut output = File::from(output);
    if output.write_all(yaml.as_bytes()).and_then(|()| output.sync_all()).is_err() {
        unlinkat(&directory, CONFIG_FILE, AtFlags::empty()).map_err(|_| export_error())?;
        return Ok(PreviewExportOutcome::Unavailable(PreviewUnavailable::Workspace));
    }
    Ok(PreviewExportOutcome::Exported)
}
