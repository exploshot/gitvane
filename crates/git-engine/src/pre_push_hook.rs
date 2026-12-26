use std::{
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

use git2::{ErrorCode, Oid, Repository};
#[cfg(unix)]
use rustix::fs::Access;
use shared_errors::Error;
use shared_types::PushWarning;

#[cfg(not(unix))]
use std::fs;

use crate::{
    command_failure::{HOOK_OUTPUT_LIMIT_BYTES, printable},
    git_environment::{HOOKS_PATH_CONFIG, capture_drained_output_with_input, optional_config},
    repository::git_err,
};

const ADVICE_KEY: &str = "advice.ignoredHook";
const LFS_CALLS: [&str; 2] = ["git lfs", "git-lfs"];
const MAX_HOOK_READ_BYTES: u64 = 64 * 1024;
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
    let mut command = shared_types::child_environment::command(&hook);
    crate::git_environment::select_repository_location_without_selection(&mut command, environment);
    command
        .args(arguments)
        .current_dir(directory)
        .env(GIT_DIR, repo.path())
        .env_remove(GIT_COMMON_DIR);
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
    let output = capture_drained_output_with_input(
        &mut command,
        name,
        Some(HOOK_OUTPUT_LIMIT_BYTES),
        HOOK_OUTPUT_LIMIT_BYTES,
        Some(input.as_bytes()),
    )
    .map_err(|error| match error {
        Error::OperationTimedOut { .. } => error,
        _ => hook_failed(name),
    })?
    .output;
    if !output.status.success() {
        let stderr = printable(&String::from_utf8_lossy(&output.stderr)).trim().to_owned();
        let stdout = printable(&String::from_utf8_lossy(&output.stdout)).trim().to_owned();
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

pub(crate) fn calls_git_lfs(repo: &Repository) -> Result<bool, Error> {
    let HookLocation::Executable(hook) = lookup_hook(repo, HOOK_NAME)? else { return Ok(false) };
    match hook_text(&hook) {
        Ok(text) => Ok(!text.contains('\0') && LFS_CALLS.iter().any(|call| text.contains(call))),
        Err(error) => {
            tracing::warn!(%error, "the pre-push hook could not be read as text");
            Ok(false)
        }
    }
}

fn hook_text(hook: &Path) -> std::io::Result<String> {
    let mut text = String::new();
    if std::fs::metadata(hook)?.is_file() {
        std::fs::File::open(hook)?.take(MAX_HOOK_READ_BYTES).read_to_string(&mut text)?;
    }
    Ok(text)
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
