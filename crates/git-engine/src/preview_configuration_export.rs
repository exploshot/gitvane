use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, OwnedFd};

use rustix::fs::{AtFlags, FileType, Mode, OFlags, fstat, mkdirat, open, openat, statat, unlinkat};
use rustix::io::Errno;
use shared_errors::{Error, Result};
use shared_types::preview::{
    MAX_PREVIEW_CONFIG_BYTES, PreviewExportOutcome, PreviewProposal, PreviewRejection,
    PreviewUnavailable, validate_preview_path,
};

use crate::repository::open_repository;

const CONFIG_DIRECTORY: &str = ".gitvane";
const CONFIG_FILE: &str = "preview.yaml";
const ALTERNATE_CONFIG_FILE: &str = "preview.yml";
const EXPORT_ERROR: &str = "preview configuration export is unavailable";
const PATH_ARGUMENT_SUFFIXES: &[&str] =
    &[".py", ".sh", ".js", ".mjs", ".cjs", ".ts", ".json", ".toml", ".yaml", ".yml"];

fn export_error() -> Error {
    Error::Validation { reason: EXPORT_ERROR.to_owned() }
}

fn open_directory(root: &impl AsFd, relative: &str) -> std::result::Result<OwnedFd, Errno> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = openat(root, ".", flags, Mode::empty())?;
    if relative != "." {
        for component in relative.split('/') {
            directory = openat(&directory, component, flags, Mode::empty())?;
        }
    }
    Ok(directory)
}

fn referenced_path_type(root: &OwnedFd, relative: &str) -> Option<FileType> {
    if relative == "." {
        return Some(FileType::Directory);
    }
    let (directory, file) = match relative.rsplit_once('/') {
        Some((parent, file)) => (parent, file),
        None => (".", relative),
    };
    let Ok(directory) = open_directory(root, directory) else {
        return None;
    };
    let Ok(entry) = openat(
        &directory,
        file,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) else {
        return None;
    };
    match fstat(&entry) {
        Ok(stat) => Some(FileType::from_raw_mode(stat.st_mode)),
        Err(_) => None,
    }
}

fn referenced_argument(argument: &str) -> Option<&str> {
    if argument.starts_with('-') || argument.contains("://") {
        return None;
    }
    if argument == "." {
        return Some(argument);
    }
    if let Some(relative) = argument.strip_prefix("./") {
        return Some(relative);
    }
    if argument.starts_with("../") || argument.starts_with('/') {
        return Some(argument);
    }
    if argument.contains('/')
        || PATH_ARGUMENT_SUFFIXES.iter().any(|suffix| argument.ends_with(suffix))
    {
        return Some(argument);
    }
    None
}

fn validate_referenced_paths(
    root: &OwnedFd,
    proposal: &PreviewProposal,
) -> std::result::Result<(), PreviewExportOutcome> {
    let project_root = open_directory(root, &proposal.project_root)
        .map_err(|_| PreviewExportOutcome::Unavailable(PreviewUnavailable::ProjectRoot))?;
    for command in [&proposal.install, &proposal.start] {
        if command.executable.contains('/') {
            let relative = if let Some(relative) = command.executable.strip_prefix("./") {
                relative
            } else {
                &command.executable
            };
            if !matches!(referenced_path_type(&project_root, relative), Some(FileType::RegularFile))
            {
                return Err(PreviewExportOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
        }
        for argument in &command.args {
            let Some(relative) = referenced_argument(argument) else {
                continue;
            };
            if validate_preview_path(relative).is_err() {
                return Err(PreviewExportOutcome::Rejected(PreviewRejection::InvalidPath));
            }
            if !matches!(
                referenced_path_type(&project_root, relative),
                Some(FileType::RegularFile | FileType::Directory)
            ) {
                return Err(PreviewExportOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
        }
    }
    Ok(())
}

pub fn export_preview_configuration_file(
    repository_path: &str,
    proposal: &PreviewProposal,
    yaml: &str,
) -> Result<PreviewExportOutcome> {
    if let Err(rejection) = proposal.validate() {
        return Ok(PreviewExportOutcome::Rejected(rejection));
    }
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
    if let Err(outcome) = validate_referenced_paths(&root, proposal) {
        return Ok(outcome);
    }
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
    match statat(&directory, ALTERNATE_CONFIG_FILE, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => return Ok(PreviewExportOutcome::Rejected(PreviewRejection::ExportExists)),
        Err(Errno::NOENT) => {}
        Err(_) => return Ok(PreviewExportOutcome::Unavailable(PreviewUnavailable::Workspace)),
    }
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
