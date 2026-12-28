use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use rustix::fs::{Access, access};
use shared_errors::{Error, Result};

pub const CLI_LINK_FOLDERS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

const TOOL_NAME: &str = "gv";
const APP_NAME: &str = "GitVane.app";
const APP_EXTENSION: &str = "app";
const VOLUMES: &str = "/Volumes";
const TRANSLOCATED: &str = "AppTranslocation";
const NOT_OURS: &str = "the entry there does not belong to GitVane and stays as it is";
const NO_FOLDER: &str = "there is no folder this user may write to";
const MOVE_FIRST: &str = "move GitVane to Applications first";
const NOT_BUNDLED: &str = "this copy of GitVane carries no gv";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliLink {
    NotSetUp { at: PathBuf },
    SetUp { at: PathBuf },
    Broken { at: PathBuf },
    Foreign { at: PathBuf },
    NeedsCommand { command: String },
    MoveToApplications,
    NotBundled,
}

enum Entry {
    Absent,
    Ours,
    Foreign,
}

fn failed(path: &Path, reason: impl ToString) -> Error {
    Error::CliLink { path: path.to_path_buf(), reason: reason.to_string() }
}

fn entry(at: &Path) -> Result<Entry> {
    match fs::symlink_metadata(at) {
        Ok(metadata) if metadata.is_symlink() => {
            let target = fs::read_link(at).map_err(|error| failed(at, error))?;
            let ours = target.file_name().is_some_and(|name| name == TOOL_NAME)
                && target.components().any(|part| part.as_os_str() == APP_NAME);
            Ok(if ours { Entry::Ours } else { Entry::Foreign })
        }
        Ok(_) => Ok(Entry::Foreign),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Entry::Absent),
        Err(error) => Err(failed(at, error)),
    }
}

fn leads_to(at: &Path, bundled: &Path) -> Result<bool> {
    match fs::canonicalize(at) {
        Ok(found) => {
            Ok(found == fs::canonicalize(bundled).map_err(|error| failed(bundled, error))?)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(failed(at, error)),
    }
}

fn writable(folder: &Path) -> bool {
    folder.is_dir() && access(folder, Access::WRITE_OK | Access::EXEC_OK).is_ok()
}

fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

fn link_command(bundled: &Path, at: &Path, replace: bool) -> String {
    let flags = if replace { "-sfn" } else { "-s" };
    let link = format!("sudo ln {flags} {} {}", quoted(bundled), quoted(at));
    match at.parent().filter(|folder| !folder.is_dir()) {
        Some(folder) => format!("sudo mkdir -p {} && {link}", quoted(folder)),
        None => link,
    }
}

fn runs_from_elsewhere(executable: &Path) -> bool {
    executable.starts_with(VOLUMES)
        || executable.components().any(|part| part.as_os_str() == TRANSLOCATED)
}

fn bundled_tool(executable: &Path) -> Option<PathBuf> {
    executable
        .ancestors()
        .nth(3)
        .filter(|app| app.extension().is_some_and(|extension| extension == APP_EXTENSION))?;
    Some(executable.with_file_name(TOOL_NAME)).filter(|tool| tool.is_file())
}

pub fn cli_link(executable: &Path, folders: &[PathBuf]) -> Result<Option<CliLink>> {
    if runs_from_elsewhere(executable) {
        return Ok(Some(CliLink::MoveToApplications));
    }
    let Some(bundled) = bundled_tool(executable) else {
        return Ok(Some(CliLink::NotBundled));
    };
    for folder in folders {
        let at = folder.join(TOOL_NAME);
        if let Entry::Ours = entry(&at)? {
            let state = match (leads_to(&at, &bundled)?, writable(folder)) {
                (true, _) => CliLink::SetUp { at },
                (false, true) => CliLink::Broken { at },
                (false, false) => {
                    CliLink::NeedsCommand { command: link_command(&bundled, &at, true) }
                }
            };
            return Ok(Some(state));
        }
    }
    for folder in folders {
        let at = folder.join(TOOL_NAME);
        if let Entry::Foreign = entry(&at)? {
            return Ok(Some(CliLink::Foreign { at }));
        }
        if writable(folder) {
            return Ok(Some(CliLink::NotSetUp { at }));
        }
    }
    Ok(folders.last().map(|folder| {
        let command = link_command(&bundled, &folder.join(TOOL_NAME), false);
        CliLink::NeedsCommand { command }
    }))
}

pub fn set_up_cli_link(executable: &Path, folders: &[PathBuf]) -> Result<PathBuf> {
    let bundled = bundled_tool(executable).ok_or_else(|| failed(executable, NOT_BUNDLED))?;
    let (at, broken) = match cli_link(executable, folders)? {
        Some(CliLink::NotSetUp { at }) => (at, false),
        Some(CliLink::Broken { at }) => (at, true),
        Some(CliLink::SetUp { at }) => return Ok(at),
        Some(CliLink::Foreign { at }) => return Err(failed(&at, NOT_OURS)),
        Some(CliLink::MoveToApplications) => return Err(failed(executable, MOVE_FIRST)),
        Some(CliLink::NotBundled) => return Err(failed(executable, NOT_BUNDLED)),
        Some(CliLink::NeedsCommand { .. }) | None => return Err(failed(executable, NO_FOLDER)),
    };
    if broken {
        fs::remove_file(&at).map_err(|error| failed(&at, error))?;
    }
    symlink(&bundled, &at).map_err(|error| failed(&at, error))?;
    Ok(at)
}

pub fn remove_cli_link(at: &Path) -> Result<()> {
    match entry(at)? {
        Entry::Ours => fs::remove_file(at).map_err(|error| failed(at, error)),
        Entry::Absent => Ok(()),
        Entry::Foreign => Err(failed(at, NOT_OURS)),
    }
}
