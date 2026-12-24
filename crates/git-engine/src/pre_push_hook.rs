use std::{
    fs::File,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use git2::{ErrorCode, Oid, Repository};
#[cfg(unix)]
use rustix::fs::Access;
use shared_errors::Error;
use shared_types::PushWarning;

#[cfg(not(unix))]
use std::fs;

use crate::{
    command_failure::bounded_hook_output,
    git_environment::{
        HOOKS_PATH_CONFIG, isolate_limited_process, optional_config, wait_within_limit,
    },
    repository::git_err,
};

const ADVICE_KEY: &str = "advice.ignoredHook";
const HOOK_NAME: &str = "pre-push";
const DEFAULT_HOOK_DIRECTORY: &str = "hooks";
const OP_CONFIG: &str = "read_pre_push_hook_config";
const HOOK_RUN_FAILED: &str = "configured hook could not run";
const OP_INSPECT: &str = "inspect_pre_push_hook";
pub(crate) const FAILED: &str = "configured pre-push hook refused or could not run";
const DELETE_REF: &str = "(delete)";
const ABSENT_OBJECT_DIGIT: &str = "0";
const FIELD_SEPARATOR: &str = " ";
const LINE_END: &str = "\n";
const GIT_DIR: &str = "GIT_DIR";
const GIT_WORK_TREE: &str = "GIT_WORK_TREE";
const GIT_COMMON_DIR: &str = "GIT_COMMON_DIR";
const LFS_SKIP_PUSH_ENV: &str = "GIT_LFS_SKIP_PUSH";
const LFS_SKIP_PUSH_ENABLED: &str = "1";
pub(crate) struct PushRefs<'a> {
    pub(crate) skip_lfs_push: bool,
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
    let PushRefs { skip_lfs_push, local_ref, local_oid, remote_ref, remote_oid } = refs;
    let input = if local_oid == remote_oid {
        String::new()
    } else {
        let source_ref = match local_ref {
            Some(reference) => reference,
            None => DELETE_REF,
        };
        let object_name = local_oid.or(remote_oid).ok_or_else(|| hook_failed(HOOK_NAME))?;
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
    run_hook(
        repo,
        environment,
        HOOK_NAME,
        &[remote_name, remote_url],
        &input,
        skip_lfs_push,
        |stderr| Error::PushHookRejected {
            remote_name: remote_name.to_owned(),
            hook: HOOK_NAME.to_owned(),
            stderr,
        },
    )
}

pub(crate) fn run_hook(
    repo: &Repository,
    environment: crate::GitEnvironmentPolicy,
    name: &'static str,
    arguments: &[&str],
    input: &str,
    skip_lfs_push: bool,
    rejected: impl FnOnce(String) -> Error,
) -> Result<Option<PushWarning>, Error> {
    let hook = match lookup_hook(repo, name)? {
        HookLocation::Missing => return Ok(None),
        HookLocation::Ignored(hook) => return ignored_hook(repo, &hook),
        HookLocation::Executable(hook) => hook,
    };
    let directory = match repo.workdir() {
        Some(path) => path,
        None => repo.path(),
    };
    let stderr_file = tempfile::tempfile().map_err(|_| hook_failed(name))?;
    let stdout_file = tempfile::tempfile().map_err(|_| hook_failed(name))?;
    let mut command = Command::new(&hook);
    crate::git_environment::select_repository_location_without_selection(&mut command, environment);
    command
        .args(arguments)
        .current_dir(directory)
        .env(GIT_DIR, repo.path())
        .env_remove(GIT_COMMON_DIR)
        .stdin(Stdio::piped())
        .stdout(Stdio::from(stdout_file.try_clone().map_err(|_| hook_failed(name))?))
        .stderr(Stdio::from(stderr_file.try_clone().map_err(|_| hook_failed(name))?));
    match repo.workdir() {
        Some(workdir) => {
            command.env(GIT_WORK_TREE, workdir);
        }
        None => {
            command.env_remove(GIT_WORK_TREE);
        }
    }
    if skip_lfs_push {
        command.env(LFS_SKIP_PUSH_ENV, LFS_SKIP_PUSH_ENABLED);
    }
    isolate_limited_process(&mut command);
    let mut child = command.spawn().map_err(|_| hook_failed(name))?;
    let written = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(input.as_bytes()),
        None => Err(io::Error::from(ErrorKind::NotConnected)),
    };
    let status = wait_within_limit(&mut child, name)?;
    written.or_else(|error| unread_input(error, name))?;
    if !status.success() {
        let stderr = captured_output(stderr_file, name)?;
        let stdout = captured_output(stdout_file, name)?;
        return Err(rejected(crate::command_failure::full_failure_detail(
            stdout.as_bytes(),
            stderr.as_bytes(),
        )));
    }
    Ok(None)
}

enum HookLocation {
    Missing,
    Ignored(PathBuf),
    Executable(PathBuf),
}

pub(crate) fn hook_installed(repo: &Repository, name: &str) -> Result<bool, Error> {
    Ok(matches!(lookup_hook(repo, name)?, HookLocation::Executable(_)))
}

fn lookup_hook(repo: &Repository, name: &str) -> Result<HookLocation, Error> {
    let config = repo.config().map_err(|error| git_err(OP_CONFIG, error))?;
    let directory = match optional_config(config.get_path(HOOKS_PATH_CONFIG), OP_CONFIG)? {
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
    let hook = directory.join(name);
    #[cfg(unix)]
    let access = rustix::fs::access(&hook, Access::EXEC_OK).map_err(std::io::Error::from);
    #[cfg(not(unix))]
    let access = fs::metadata(&hook).map(drop);
    match access {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            return Ok(HookLocation::Ignored(hook));
        }
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(HookLocation::Missing);
        }
        Err(error) => {
            return Err(Error::Repo {
                operation: OP_INSPECT,
                path: Some(hook),
                detail: error.to_string(),
            });
        }
    }
    Ok(HookLocation::Executable(hook))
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

fn hook_failed(name: &'static str) -> Error {
    match name {
        HOOK_NAME => Error::Validation { reason: FAILED.to_owned() },
        operation => Error::Git { operation, detail: HOOK_RUN_FAILED.to_owned() },
    }
}

fn captured_output(file: File, name: &'static str) -> Result<String, Error> {
    bounded_hook_output(&file).map_err(|_| hook_failed(name))
}

fn unread_input(error: std::io::Error, name: &'static str) -> Result<(), Error> {
    match error.kind() {
        ErrorKind::BrokenPipe => Ok(()),
        _ => Err(hook_failed(name)),
    }
}
