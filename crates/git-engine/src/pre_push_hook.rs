use std::{
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use git2::{ErrorCode, Oid, Repository};
#[cfg(unix)]
use rustix::{fs::Access, io::Errno};
use shared_errors::Error;
use shared_types::PushWarning;

#[cfg(not(unix))]
use std::fs;

use crate::repository::git_err;

const ADVICE_KEY: &str = "advice.ignoredHook";
const HOOK_NAME: &str = "pre-push";
const HOOK_STDERR_LIMIT_BYTES: u64 = 2048;
const CONTROL_REPLACEMENT: char = ' ';
const DEFAULT_HOOK_DIRECTORY: &str = "hooks";
const OP_CONFIG: &str = "read_pre_push_hook_config";
const OP_INSPECT: &str = "inspect_pre_push_hook";
pub(crate) const FAILED: &str = "configured pre-push hook refused or could not run";
const DELETE_REF: &str = "(delete)";
const ABSENT_OBJECT_DIGIT: &str = "0";
const FIELD_SEPARATOR: &str = " ";
const LINE_END: &str = "\n";
const GIT_DIR: &str = "GIT_DIR";
const GIT_WORK_TREE: &str = "GIT_WORK_TREE";
const GIT_COMMON_DIR: &str = "GIT_COMMON_DIR";
pub(crate) struct PushRefs<'a> {
    pub(crate) local_ref: Option<&'a str>,
    pub(crate) local_oid: Option<Oid>,
    pub(crate) remote_ref: &'a str,
    pub(crate) remote_oid: Option<Oid>,
}

pub(crate) fn run(
    repo: &Repository,
    environment: crate::GitEnvironmentPolicy,
    remote_name: &str,
    remote_url: &str,
    refs: PushRefs<'_>,
) -> Result<Option<PushWarning>, Error> {
    let PushRefs { local_ref, local_oid, remote_ref, remote_oid } = refs;
    let hook = hook_path(repo, environment)?;
    #[cfg(unix)]
    match rustix::fs::access(&hook, Access::EXEC_OK) {
        Ok(()) => {}
        Err(Errno::ACCESS) => return ignored_hook(repo, &hook),
        Err(Errno::NOENT | Errno::NOTDIR) => return Ok(None),
        Err(error) => {
            return Err(Error::Repo {
                operation: OP_INSPECT,
                path: Some(hook),
                detail: error.to_string(),
            });
        }
    }
    #[cfg(not(unix))]
    match fs::metadata(&hook) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            return ignored_hook(repo, &hook);
        }
        Err(error)
            if error.kind() == ErrorKind::NotFound
                || error.raw_os_error() == Some(libc::ENOTDIR) =>
        {
            return Ok(None);
        }
        Err(error) => {
            return Err(Error::Repo {
                operation: OP_INSPECT,
                path: Some(hook),
                detail: error.to_string(),
            });
        }
    }
    let directory = match repo.workdir() {
        Some(path) => path,
        None => repo.path(),
    };
    let mut command = Command::new(&hook);
    command
        .arg(remote_name)
        .arg(remote_url)
        .current_dir(directory)
        .env(GIT_DIR, repo.path())
        .env_remove(GIT_COMMON_DIR)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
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
        format!(
            "{source_ref}{FIELD_SEPARATOR}{source_oid}{FIELD_SEPARATOR}{remote_ref}{FIELD_SEPARATOR}{destination_oid}{LINE_END}"
        )
    };
    let written = child
        .stdin
        .take()
        .ok_or_else(|| Error::Validation { reason: FAILED.to_owned() })?
        .write_all(input.as_bytes());
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| Error::Validation { reason: FAILED.to_owned() })
        .and_then(|stream| bounded_output(stream).map_err(|_| hook_failed()))?;
    let status = child.wait().map_err(|_| hook_failed())?;
    written.or_else(unread_input)?;
    if !status.success() {
        return Err(Error::PushHookRejected {
            remote_name: remote_name.to_owned(),
            hook: HOOK_NAME.to_owned(),
            stderr,
        });
    }
    Ok(None)
}

pub(crate) fn ignored_hook(repo: &Repository, hook: &Path) -> Result<Option<PushWarning>, Error> {
    let config = repo.config().map_err(|error| git_err(OP_CONFIG, error))?;
    let enabled = match config.get_bool(ADVICE_KEY) {
        Ok(enabled) => enabled,
        Err(error) if error.code() == ErrorCode::NotFound => true,
        Err(error) => return Err(git_err(OP_CONFIG, error)),
    };
    Ok(enabled.then(|| PushWarning::IgnoredHook { path: hook.to_string_lossy().into_owned() }))
}

fn hook_path(
    repo: &Repository,
    environment: crate::GitEnvironmentPolicy,
) -> Result<PathBuf, Error> {
    let directory = match crate::git_environment::configured_hooks_path(repo, environment)? {
        Some(path) => {
            if path.is_absolute() {
                path
            } else {
                match repo.workdir() {
                    Some(workdir) => workdir.join(path),
                    None => repo.path().join(path),
                }
            }
        }
        None => repo.commondir().join(DEFAULT_HOOK_DIRECTORY),
    };
    Ok(directory.join(HOOK_NAME))
}

fn hook_failed() -> Error {
    Error::Validation { reason: FAILED.to_owned() }
}

fn bounded_output(mut stream: impl Read) -> io::Result<String> {
    let mut captured = Vec::new();
    (&mut stream).take(HOOK_STDERR_LIMIT_BYTES).read_to_end(&mut captured)?;
    io::copy(&mut stream, &mut io::sink())?;
    let text: String = String::from_utf8_lossy(&captured)
        .chars()
        .map(|character| if character.is_control() { CONTROL_REPLACEMENT } else { character })
        .collect();
    Ok(text.trim().to_owned())
}

fn unread_input(error: std::io::Error) -> Result<(), Error> {
    match error.kind() {
        ErrorKind::BrokenPipe => Ok(()),
        _ => Err(Error::Validation { reason: FAILED.to_owned() }),
    }
}
