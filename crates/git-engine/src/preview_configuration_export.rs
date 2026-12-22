use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};

use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, fchmod, fstat, mkdirat, open, openat, renameat, statat,
    unlinkat,
};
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
const EDITED_CONFIG_FILE: &str = "preview.yaml.gitvane-edit";
const READ_DIRECTORY: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const EXPORT_ERROR: &str = "preview configuration export is unavailable";
const PATH_ARGUMENT_SUFFIXES: &[&str] =
    &[".py", ".sh", ".js", ".mjs", ".cjs", ".ts", ".json", ".toml", ".yaml", ".yml"];

fn export_error() -> Error {
    Error::Validation { reason: EXPORT_ERROR.to_owned() }
}

fn open_directory(root: &impl AsFd, relative: &str) -> std::result::Result<OwnedFd, Errno> {
    let mut directory = openat(root, ".", READ_DIRECTORY, Mode::empty())?;
    if relative != "." {
        for component in relative.split('/') {
            directory = openat(&directory, component, READ_DIRECTORY, Mode::empty())?;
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

struct ExistingConfiguration {
    name: &'static str,
    mode: Mode,
}

fn existing_configuration(
    directory: &OwnedFd,
) -> std::result::Result<Option<ExistingConfiguration>, PreviewExportOutcome> {
    let mut existing = None;
    for name in [CONFIG_FILE, ALTERNATE_CONFIG_FILE] {
        match statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) if existing.is_some() => {
                return Err(PreviewExportOutcome::Rejected(PreviewRejection::InvalidConfiguration));
            }
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => {
                let mode = Mode::from_raw_mode(stat.st_mode);
                existing = Some(ExistingConfiguration { name, mode });
            }
            Ok(_) => return Err(PreviewExportOutcome::Rejected(PreviewRejection::InvalidPath)),
            Err(Errno::NOENT) => {}
            Err(_) => {
                return Err(PreviewExportOutcome::Unavailable(PreviewUnavailable::Workspace));
            }
        }
    }
    Ok(existing)
}

pub fn read_preview_configuration_file(
    repository_path: &str,
) -> std::result::Result<Option<String>, PreviewRejection> {
    let invalid = |_| PreviewRejection::InvalidConfiguration;
    let repository = open_repository(repository_path).map_err(|_| invalid(Errno::NOENT))?;
    let Some(root) = repository.workdir() else {
        return Ok(None);
    };
    let root = open(root, READ_DIRECTORY, Mode::empty()).map_err(invalid)?;
    let directory = match openat(&root, CONFIG_DIRECTORY, READ_DIRECTORY, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(PreviewRejection::InvalidPath),
    };
    let existing = existing_configuration(&directory).map_err(|outcome| match outcome {
        PreviewExportOutcome::Rejected(rejection) => rejection,
        PreviewExportOutcome::Exported | PreviewExportOutcome::Unavailable(_) => {
            PreviewRejection::InvalidConfiguration
        }
    })?;
    let Some(existing) = existing else {
        return Ok(None);
    };
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = openat(&directory, existing.name, flags, Mode::empty()).map_err(invalid)?;
    let mut text = String::new();
    File::from(file)
        .take(MAX_PREVIEW_CONFIG_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| PreviewRejection::InvalidConfiguration)?;
    if text.len() > MAX_PREVIEW_CONFIG_BYTES {
        return Err(PreviewRejection::ConfigurationTooLarge);
    }
    Ok(Some(text))
}

pub fn export_preview_configuration_file(
    repository_path: &str,
    proposal: &PreviewProposal,
    yaml: &str,
) -> Result<PreviewExportOutcome> {
    write_configuration(repository_path, proposal, yaml, false)
}

pub fn save_preview_configuration_file(
    repository_path: &str,
    proposal: &PreviewProposal,
    yaml: &str,
) -> Result<PreviewExportOutcome> {
    write_configuration(repository_path, proposal, yaml, true)
}

fn write_configuration(
    repository_path: &str,
    proposal: &PreviewProposal,
    yaml: &str,
    replace: bool,
) -> Result<PreviewExportOutcome> {
    if let Err(rejection) = proposal.validate() {
        return Ok(PreviewExportOutcome::Rejected(rejection));
    }
    if yaml.len() > MAX_PREVIEW_CONFIG_BYTES {
        return Ok(PreviewExportOutcome::Rejected(PreviewRejection::ConfigurationTooLarge));
    }
    let repository = open_repository(repository_path)?;
    let root = repository.workdir().ok_or_else(export_error)?;
    let root = match open(root, READ_DIRECTORY, Mode::empty()) {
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
    let directory = match openat(&root, CONFIG_DIRECTORY, READ_DIRECTORY, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::LOOP | Errno::NOTDIR) => {
            return Ok(PreviewExportOutcome::Rejected(PreviewRejection::InvalidPath));
        }
        Err(_) => return Ok(PreviewExportOutcome::Unavailable(PreviewUnavailable::Workspace)),
    };
    let existing = match existing_configuration(&directory) {
        Ok(existing) => existing,
        Err(outcome) => return Ok(outcome),
    };
    if existing.is_some() && !replace {
        return Ok(PreviewExportOutcome::Rejected(PreviewRejection::ExportExists));
    }
    let written = if existing.is_some() { EDITED_CONFIG_FILE } else { CONFIG_FILE };
    if existing.is_some()
        && !matches!(unlinkat(&directory, written, AtFlags::empty()), Ok(()) | Err(Errno::NOENT))
    {
        return Ok(PreviewExportOutcome::Unavailable(PreviewUnavailable::Workspace));
    }
    let output = match openat(
        &directory,
        written,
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
    let saved = output.write_all(yaml.as_bytes()).and_then(|()| {
        if let Some(existing) = &existing {
            fchmod(&output, existing.mode)?;
        }
        output.sync_all()?;
        if let Some(existing) = &existing {
            renameat(&directory, written, &directory, existing.name)?;
        }
        Ok(())
    });
    if saved.is_err() {
        unlinkat(&directory, written, AtFlags::empty()).map_err(|_| export_error())?;
        return Ok(PreviewExportOutcome::Unavailable(PreviewUnavailable::Workspace));
    }
    Ok(PreviewExportOutcome::Exported)
}
