use std::{
    ffi::OsStr,
    fs, io,
    io::Write,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

use git2::{ErrorCode, ObjectType, Oid, Repository};
use shared_errors::Error;

use crate::repository::git_err;

const CONFIG_KEY: &str = "core.hooksPath";
const HOOK_NAME: &str = "pre-push";
const TRACKED_HOOK_PATH: &str = ".claude/hooks/git/pre-push";
const NIX_PYTHON_ENV: &str = "GITVANE_PYTHON";
const NIX_STORE: &str = "/nix/store";
const PYTHON_PACKAGE: &str = "-python3-";
const PYTHON_BINARY: &str = "python3";
const PYTHON_DIRECTORY: &str = "bin";
const NIX_HASH_LENGTH: usize = 32;
const NIX_BASE32: &str = "0123456789abcdfghijklmnpqrsvwxyz";
const PYTHON_SCRIPT_ARG: &str = "-c";
const DEFAULT_HOOK_DIRECTORY: &str = "hooks";
const OP_CONFIG: &str = "read_pre_push_hook_config";
const UNAVAILABLE: &str = "configured pre-push hook is missing or not executable";
const FAILED: &str = "configured pre-push hook refused or could not run";
const ALTERED: &str = "configured pre-push hook differs from the tracked hook at HEAD";
const PYTHON_UNAVAILABLE: &str = "pre-push GITVANE_PYTHON must name a regular /nix/store/<hash>-python3-<version>/bin/python3 interpreter";
const DELETE_REF: &str = "(delete)";
const ABSENT_OBJECT_DIGIT: &str = "0";
const FIELD_SEPARATOR: &str = " ";
const LINE_END: &str = "\n";
const GIT_DIR: &str = "GIT_DIR";
const GIT_WORK_TREE: &str = "GIT_WORK_TREE";
const GIT_COMMON_DIR: &str = "GIT_COMMON_DIR";
#[cfg(unix)]
const EXECUTABLE_MASK: u32 = 0o111;

pub(crate) fn run(
    repo: &Repository,
    remote_name: &str,
    remote_url: &str,
    local_ref: Option<&str>,
    local_oid: Option<Oid>,
    remote_ref: &str,
    remote_oid: Option<Oid>,
) -> Result<(), Error> {
    let hook = hook_path(repo)?;
    let tracked_path = repo.workdir().map(|workdir| workdir.join(TRACKED_HOOK_PATH));
    let tracked_hook =
        if tracked_path.as_deref() == Some(hook.as_path()) { tracked_hook(repo)? } else { None };
    match fs::symlink_metadata(&hook) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound && tracked_hook.is_none() => {
            return Ok(());
        }
        Err(_) => return Err(Error::Validation { reason: UNAVAILABLE.to_owned() }),
    }
    let metadata =
        fs::metadata(&hook).map_err(|_| Error::Validation { reason: UNAVAILABLE.to_owned() })?;
    if !metadata.is_file() || !executable(&metadata) {
        return Err(Error::Validation { reason: UNAVAILABLE.to_owned() });
    }
    let directory = match repo.workdir() {
        Some(path) => path,
        None => repo.path(),
    };
    let mut command = if let Some(source) = tracked_hook {
        let installed =
            fs::read(&hook).map_err(|_| Error::Validation { reason: UNAVAILABLE.to_owned() })?;
        if installed != source {
            return Err(Error::Validation { reason: ALTERED.to_owned() });
        }
        let script = String::from_utf8(source)
            .map_err(|_| Error::Validation { reason: ALTERED.to_owned() })?;
        let mut pinned = Command::new(nix_python()?);
        pinned.arg(PYTHON_SCRIPT_ARG).arg(script);
        pinned
    } else {
        Command::new(&hook)
    };
    command
        .arg(remote_name)
        .arg(remote_url)
        .current_dir(directory)
        .env(GIT_DIR, repo.path())
        .env_remove(GIT_COMMON_DIR)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match repo.workdir() {
        Some(workdir) => {
            command.env(GIT_WORK_TREE, workdir);
        }
        None => {
            command.env_remove(GIT_WORK_TREE);
        }
    }
    let mut child = command.spawn().map_err(|_| Error::Validation { reason: FAILED.to_owned() })?;
    let input = if local_oid == remote_oid {
        String::new()
    } else {
        let source_ref = match local_ref {
            Some(reference) => reference,
            None => DELETE_REF,
        };
        let object_name = local_oid
            .or(remote_oid)
            .ok_or_else(|| Error::Validation { reason: FAILED.to_owned() })?;
        let absent_oid = ABSENT_OBJECT_DIGIT.repeat(object_name.to_string().len());
        let source_oid = match local_oid {
            Some(oid) => oid.to_string(),
            None => absent_oid.clone(),
        };
        let destination_oid = match remote_oid {
            Some(oid) => oid.to_string(),
            None => absent_oid,
        };
        format!("{source_ref}{FIELD_SEPARATOR}{source_oid}{FIELD_SEPARATOR}{remote_ref}{FIELD_SEPARATOR}{destination_oid}{LINE_END}")
    };
    let written = child
        .stdin
        .take()
        .ok_or_else(|| Error::Validation { reason: FAILED.to_owned() })?
        .write_all(input.as_bytes());
    let status = child.wait().map_err(|_| Error::Validation { reason: FAILED.to_owned() })?;
    written.map_err(|_| Error::Validation { reason: FAILED.to_owned() })?;
    if !status.success() {
        return Err(Error::Validation { reason: FAILED.to_owned() });
    }
    Ok(())
}

fn tracked_hook(repo: &Repository) -> Result<Option<Vec<u8>>, Error> {
    let tree = repo
        .head()
        .and_then(|head| head.peel_to_tree())
        .map_err(|error| git_err(OP_CONFIG, error))?;
    let entry = match tree.get_path(Path::new(TRACKED_HOOK_PATH)) {
        Ok(entry) => entry,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(OP_CONFIG, error)),
    };
    if entry.kind() != Some(ObjectType::Blob) {
        return Err(Error::Validation { reason: ALTERED.to_owned() });
    }
    let blob = repo.find_blob(entry.id()).map_err(|error| git_err(OP_CONFIG, error))?;
    Ok(Some(blob.content().to_vec()))
}

fn nix_python() -> Result<PathBuf, Error> {
    let configured = std::env::var_os(NIX_PYTHON_ENV)
        .ok_or_else(|| Error::Validation { reason: PYTHON_UNAVAILABLE.to_owned() })?;
    let path = Path::new(&configured);
    let suffix = path
        .strip_prefix(NIX_STORE)
        .map_err(|_| Error::Validation { reason: PYTHON_UNAVAILABLE.to_owned() })?;
    let mut components = suffix.components();
    let package = match components.next() {
        Some(Component::Normal(name)) => name.to_str(),
        _ => None,
    };
    let package_valid = package.is_some_and(|name| {
        let Some((hash, version)) = name.split_once(PYTHON_PACKAGE) else {
            return false;
        };
        hash.len() == NIX_HASH_LENGTH
            && hash.bytes().all(|byte| NIX_BASE32.as_bytes().contains(&byte))
            && !version.is_empty()
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    });
    if !path.is_absolute()
        || !package_valid
        || components.next() != Some(Component::Normal(OsStr::new(PYTHON_DIRECTORY)))
        || components.next() != Some(Component::Normal(OsStr::new(PYTHON_BINARY)))
        || components.next().is_some()
    {
        return Err(Error::Validation { reason: PYTHON_UNAVAILABLE.to_owned() });
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| Error::Validation { reason: PYTHON_UNAVAILABLE.to_owned() })?;
    if !metadata.file_type().is_file() || !executable(&metadata) {
        return Err(Error::Validation { reason: PYTHON_UNAVAILABLE.to_owned() });
    }
    let resolved = fs::canonicalize(path)
        .map_err(|_| Error::Validation { reason: PYTHON_UNAVAILABLE.to_owned() })?;
    if resolved.as_os_str() != path.as_os_str() {
        return Err(Error::Validation { reason: PYTHON_UNAVAILABLE.to_owned() });
    }
    Ok(resolved)
}

fn hook_path(repo: &Repository) -> Result<PathBuf, Error> {
    let config = repo.config().map_err(|error| git_err(OP_CONFIG, error))?;
    let directory = match config.get_path(CONFIG_KEY) {
        Ok(path) => {
            if path.is_absolute() {
                path
            } else {
                match repo.workdir() {
                    Some(workdir) => workdir.join(path),
                    None => repo.path().join(path),
                }
            }
        }
        Err(error) if error.code() == ErrorCode::NotFound => {
            repo.commondir().join(DEFAULT_HOOK_DIRECTORY)
        }
        Err(error) => return Err(git_err(OP_CONFIG, error)),
    };
    Ok(directory.join(HOOK_NAME))
}

#[cfg(unix)]
fn executable(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;

    metadata.permissions().mode() & EXECUTABLE_MASK != 0
}

#[cfg(not(unix))]
fn executable(_metadata: &fs::Metadata) -> bool {
    true
}
