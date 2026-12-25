use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::PathBuf;

#[cfg(unix)]
use rustix::fs::Access;

use git2::Repository;
use shared_errors::Error;

use crate::GitEnvironmentPolicy;
use crate::git_environment::{HOOKS_PATH_CONFIG, optional_config};
use crate::programs::{Invocation, Program, ProgramLimits, ProgramOutput, run};

const OPERATION: &str = "run_hook";
const CONFIG_OPERATION: &str = "read_hook_config";
const DEFAULT_HOOKS_DIRECTORY: &str = "hooks";
const HOOK_COMMAND_SECTION: &str = "hook";
const HOOK_COMMAND_KEY: &str = "command";
const HOOK_ENABLED_KEY: &str = "enabled";
const HOOK_OUTPUT_LIMIT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HookName {
    PreCommit,
    PrepareCommitMsg,
    CommitMsg,
    PostCommit,
    PreMergeCommit,
    PostMerge,
    PostCheckout,
    PostRewrite,
    PreRebase,
    ReferenceTransaction,
    PrePush,
    PostIndexChange,
}

impl HookName {
    pub(crate) fn file_name(self) -> &'static str {
        match self {
            Self::PreCommit => "pre-commit",
            Self::PrepareCommitMsg => "prepare-commit-msg",
            Self::CommitMsg => "commit-msg",
            Self::PostCommit => "post-commit",
            Self::PreMergeCommit => "pre-merge-commit",
            Self::PostMerge => "post-merge",
            Self::PostCheckout => "post-checkout",
            Self::PostRewrite => "post-rewrite",
            Self::PreRebase => "pre-rebase",
            Self::ReferenceTransaction => "reference-transaction",
            Self::PrePush => "pre-push",
            Self::PostIndexChange => "post-index-change",
        }
    }
}

pub(crate) struct HookCall<'a> {
    pub(crate) name: HookName,
    pub(crate) arguments: Vec<OsString>,
    pub(crate) input: Option<&'a [u8]>,
    pub(crate) environment: Vec<(&'static str, OsString)>,
}

pub(crate) enum HookOutcome {
    Absent,
    Ignored(PathBuf),
    Passed(ProgramOutput),
    Refused(ProgramOutput),
}

enum HookFile {
    Missing,
    Ignored(PathBuf),
    Executable(PathBuf),
}

fn hooks_directory(repo: &Repository) -> Result<PathBuf, Error> {
    let config =
        repo.config().map_err(|error| crate::repository::git_err(CONFIG_OPERATION, error))?;
    Ok(match optional_config(config.get_path(HOOKS_PATH_CONFIG), CONFIG_OPERATION)? {
        Some(path) if path.is_absolute() => path,
        Some(path) => match repo.workdir() {
            Some(workdir) => workdir.join(path),
            None => repo.path().join(path),
        },
        None => repo.commondir().join(DEFAULT_HOOKS_DIRECTORY),
    })
}

fn lookup_hook_file(repo: &Repository, name: HookName) -> Result<HookFile, Error> {
    let hook = hooks_directory(repo)?.join(name.file_name());
    #[cfg(unix)]
    let access = rustix::fs::access(&hook, Access::EXEC_OK).map_err(std::io::Error::from);
    #[cfg(not(unix))]
    let access = std::fs::metadata(&hook).map(drop);
    match access {
        Ok(()) => Ok(HookFile::Executable(hook)),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => Ok(HookFile::Ignored(hook)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(HookFile::Missing)
        }
        Err(error) => {
            Err(Error::Repo { operation: OPERATION, path: Some(hook), detail: error.to_string() })
        }
    }
}

struct ConfiguredHook {
    command: String,
    enabled: bool,
}

fn configured_hooks(repo: &Repository, name: HookName) -> Result<Vec<ConfiguredHook>, Error> {
    let config =
        repo.config().map_err(|error| crate::repository::git_err(CONFIG_OPERATION, error))?;
    let command_key = format!("{HOOK_COMMAND_SECTION}.{}.{HOOK_COMMAND_KEY}", name.file_name());
    let enabled_key = format!("{HOOK_COMMAND_SECTION}.{}.{HOOK_ENABLED_KEY}", name.file_name());
    let commands = crate::git_environment::config_values(&config, &command_key)?;
    let enabled = match config.get_bool(&enabled_key) {
        Ok(value) => value,
        Err(error) if error.code() == git2::ErrorCode::NotFound => true,
        Err(error) => return Err(crate::repository::git_err(CONFIG_OPERATION, error)),
    };
    Ok(commands
        .into_iter()
        .filter(|command| !command.is_empty())
        .map(|command| ConfiguredHook { command, enabled })
        .collect())
}

pub(crate) fn run_hook(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    call: HookCall<'_>,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
) -> Result<HookOutcome, Error> {
    let HookCall { name, arguments, input, environment } = call;
    let directory = match repo.workdir() {
        Some(workdir) => workdir,
        None => repo.path(),
    };
    for configured in configured_hooks(repo, name)? {
        if !configured.enabled {
            continue;
        }
        let output = run(
            repo,
            policy,
            Program {
                role: shared_errors::ProgramRole::Hook,
                configured_by: format!("hook.{}.{HOOK_COMMAND_KEY}", name.file_name()),
                invocation: Invocation::Shell {
                    script: &configured.command,
                    arguments: arguments.clone(),
                },
                directory,
                environment: environment.clone(),
                input,
                limits: ProgramLimits {
                    stdout: HOOK_OUTPUT_LIMIT_BYTES,
                    stderr: HOOK_OUTPUT_LIMIT_BYTES,
                    time: None,
                },
            },
            checkpoint,
        )?;
        if !output.status.success() {
            return Ok(HookOutcome::Refused(output));
        }
    }
    match lookup_hook_file(repo, name)? {
        HookFile::Missing => Ok(HookOutcome::Absent),
        HookFile::Ignored(path) => Ok(HookOutcome::Ignored(path)),
        HookFile::Executable(path) => {
            let output = run(
                repo,
                policy,
                Program {
                    role: shared_errors::ProgramRole::Hook,
                    configured_by: path.to_string_lossy().into_owned(),
                    invocation: Invocation::Direct { program: path.as_os_str(), arguments },
                    directory,
                    environment,
                    input,
                    limits: ProgramLimits {
                        stdout: HOOK_OUTPUT_LIMIT_BYTES,
                        stderr: HOOK_OUTPUT_LIMIT_BYTES,
                        time: None,
                    },
                },
                checkpoint,
            )?;
            if output.status.success() {
                Ok(HookOutcome::Passed(output))
            } else {
                Ok(HookOutcome::Refused(output))
            }
        }
    }
}

pub(crate) fn hook_installed(repo: &Repository, name: HookName) -> Result<bool, Error> {
    if configured_hooks(repo, name)?.into_iter().any(|hook| hook.enabled) {
        return Ok(true);
    }
    Ok(matches!(lookup_hook_file(repo, name)?, HookFile::Executable(_)))
}
