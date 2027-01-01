use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{ErrorKind, Read};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

#[cfg(unix)]
use rustix::fs::Access;

use git2::{Config, Repository};
use shared_errors::{Error, ProgramRole};

use crate::GitEnvironmentPolicy;
use crate::git_environment::{HOOKS_PATH_CONFIG, optional_config};
use crate::programs::{Invocation, Program, ProgramLimits, ProgramOutput, run};
use crate::repository::git_err;

const OPERATION: &str = "run_hook";
const CONFIG_OPERATION: &str = "read_hook_config";
const DEFAULT_HOOKS_DIRECTORY: &str = "hooks";
const IGNORED_HOOK_ADVICE: &str = "advice.ignoredHook";
const EDITOR: &str = "GIT_EDITOR";
const NO_EDITOR: &str = ":";
const HOOK_SECTION: &str = "hook.";
const HOOK_COMMAND_KEY: &str = "command";
const HOOK_EVENT_KEY: &str = "event";
const HOOK_ENABLED_KEY: &str = "enabled";
const START_FAILURE_STATUS: i32 = 1 << 8;
const UNKNOWN_HOOK: &str = "the hook name is not known to Git";
const HOOK_OUTPUT_LIMIT_BYTES: usize = 1024 * 1024;
const MAX_HOOK_READ_BYTES: u64 = 64 * 1024;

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
    PostIndexChange,
    PrePush,
    ReferenceTransaction,
}

const HOOK_NAMES: [HookName; 12] = [
    HookName::PreCommit,
    HookName::PrepareCommitMsg,
    HookName::CommitMsg,
    HookName::PostCommit,
    HookName::PreMergeCommit,
    HookName::PostMerge,
    HookName::PostCheckout,
    HookName::PostRewrite,
    HookName::PreRebase,
    HookName::PostIndexChange,
    HookName::PrePush,
    HookName::ReferenceTransaction,
];

impl HookName {
    pub(crate) fn from_file_name(file_name: &str) -> Result<Self, Error> {
        HOOK_NAMES
            .into_iter()
            .find(|name| name.file_name() == file_name)
            .ok_or_else(|| Error::Validation { reason: format!("{UNKNOWN_HOOK}: {file_name}") })
    }

    fn only_reports(self) -> bool {
        matches!(
            self,
            Self::PostCommit | Self::PostMerge | Self::PostRewrite | Self::PostIndexChange
        )
    }

    // PrePush and ReferenceTransaction bound stdout and stderr separately
    // (pre_push_hook::run_hook), so merging would hide one tail.
    fn merges_stdout_into_stderr(self) -> bool {
        !matches!(self, Self::PrePush | Self::ReferenceTransaction)
    }

    fn sees_the_index(self) -> bool {
        matches!(
            self,
            Self::PreCommit
                | Self::PrepareCommitMsg
                | Self::CommitMsg
                | Self::PostCommit
                | Self::PreMergeCommit
        )
    }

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
            Self::PostIndexChange => "post-index-change",
            Self::PrePush => "pre-push",
            Self::ReferenceTransaction => "reference-transaction",
        }
    }
}

pub(crate) struct HookCall<'a> {
    pub(crate) name: HookName,
    pub(crate) arguments: Vec<OsString>,
    pub(crate) input: Option<&'a [u8]>,
    pub(crate) environment: Vec<(&'static str, OsString)>,
}

pub(crate) struct IgnoredHook {
    pub(crate) path: PathBuf,
    pub(crate) output: Option<ProgramOutput>,
}

pub(crate) enum HookOutcome {
    Absent,
    Ignored(IgnoredHook),
    Passed(ProgramOutput),
    Refused(ProgramOutput),
}

enum HookFile {
    Missing,
    Ignored(PathBuf),
    Executable(PathBuf),
}

thread_local! {
    static HOOK_ENVIRONMENT: RefCell<Vec<(&'static str, OsString)>> =
        const { RefCell::new(Vec::new()) };
}

pub(crate) struct HookEnvironment {
    outer: usize,
}

impl HookEnvironment {
    pub(crate) fn add(values: impl IntoIterator<Item = (&'static str, OsString)>) -> Self {
        HOOK_ENVIRONMENT.with_borrow_mut(|environment| {
            let outer = environment.len();
            environment.extend(values);
            Self { outer }
        })
    }
}

impl Drop for HookEnvironment {
    fn drop(&mut self) {
        HOOK_ENVIRONMENT.with_borrow_mut(|environment| environment.truncate(self.outer));
    }
}

pub(crate) fn hooks_directory(
    repo: &Repository,
    config: &Config,
) -> Result<Option<PathBuf>, Error> {
    Ok(match optional_config(config.get_path(HOOKS_PATH_CONFIG), CONFIG_OPERATION)? {
        Some(path) if path.as_os_str().is_empty() => None,
        Some(path) if path.is_absolute() => Some(path),
        Some(path) => match repo.workdir() {
            Some(workdir) => Some(workdir.join(path)),
            None => Some(repo.path().join(path)),
        },
        None => Some(repo.commondir().join(DEFAULT_HOOKS_DIRECTORY)),
    })
}

fn lookup_hook_file(repo: &Repository, config: &Config, name: HookName) -> Result<HookFile, Error> {
    let Some(directory) = hooks_directory(repo, config)? else {
        return Ok(HookFile::Missing);
    };
    let hook = directory.join(name.file_name());
    #[cfg(unix)]
    let access = rustix::fs::access(&hook, Access::EXEC_OK).map_err(std::io::Error::from);
    #[cfg(not(unix))]
    let access = std::fs::metadata(&hook).map(drop);
    match access {
        Ok(()) => Ok(HookFile::Executable(hook)),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            match optional_config(config.get_bool(IGNORED_HOOK_ADVICE), CONFIG_OPERATION)? {
                Some(false) => Ok(HookFile::Missing),
                Some(true) | None => Ok(HookFile::Ignored(hook)),
            }
        }
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(HookFile::Missing)
        }
        Err(error) => {
            Err(Error::Repo { operation: OPERATION, path: Some(hook), detail: error.to_string() })
        }
    }
}

#[derive(Default)]
struct HookDefinition {
    events: Vec<(usize, String)>,
    command: Option<String>,
    disabled: bool,
}

struct ConfiguredHook {
    key: String,
    command: String,
}

fn configured_hooks(config: &Config, name: HookName) -> Result<Vec<ConfiguredHook>, Error> {
    let mut definitions = BTreeMap::<String, HookDefinition>::new();
    let mut entries = config.entries(None).map_err(|error| git_err(CONFIG_OPERATION, error))?;
    let mut position = 0;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(CONFIG_OPERATION, error))?;
        if !entry.name_bytes().starts_with(HOOK_SECTION.as_bytes()) {
            continue;
        }
        let key = entry.name().map_err(|error| git_err(CONFIG_OPERATION, error))?;
        let variable = &key[HOOK_SECTION.len()..];
        let Some((hook, variable)) = variable.rsplit_once('.') else {
            continue;
        };
        if !matches!(variable, HOOK_COMMAND_KEY | HOOK_EVENT_KEY | HOOK_ENABLED_KEY) {
            continue;
        }
        if variable == HOOK_ENABLED_KEY && !entry.has_value() {
            definitions.entry(hook.to_owned()).or_default().disabled = false;
            position += 1;
            continue;
        }
        if !entry.has_value() {
            return Err(Error::Validation { reason: format!("missing value for '{key}'") });
        }
        let value = entry.value().map_err(|error| git_err(CONFIG_OPERATION, error))?;
        let definition = definitions.entry(hook.to_owned()).or_default();
        position += 1;
        match variable {
            HOOK_COMMAND_KEY => definition.command = Some(value.to_owned()),
            HOOK_EVENT_KEY if value.is_empty() => definition.events.clear(),
            HOOK_EVENT_KEY => {
                definition.events.retain(|(_, event)| event != value);
                definition.events.push((position, value.to_owned()));
            }
            _ => {
                let enabled = Config::parse_bool(value);
                let keeps_previous = enabled.is_err() && definition.disabled;
                definition.disabled = keeps_previous || enabled.is_ok_and(|enabled| !enabled);
            }
        }
    }
    let mut hooks = Vec::new();
    for (hook, definition) in definitions {
        if definition.disabled || definition.events.is_empty() {
            continue;
        }
        let key = format!("{HOOK_SECTION}{hook}.{HOOK_COMMAND_KEY}");
        let command = definition.command.ok_or_else(|| Error::Validation {
            reason: format!(
                "'{key}' must be configured or '{HOOK_SECTION}{hook}.{HOOK_EVENT_KEY}' must be removed"
            ),
        })?;
        for (position, event) in definition.events {
            if event == name.file_name() {
                hooks.push((
                    position,
                    ConfiguredHook { key: key.clone(), command: command.clone() },
                ));
            }
        }
    }
    hooks.sort_by_key(|(position, _)| *position);
    Ok(hooks.into_iter().map(|(_, hook)| hook).collect())
}

pub(crate) fn hook_installed(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    name: HookName,
) -> Result<bool, Error> {
    let config = crate::caller_config::load(Some(repo), policy)?;
    Ok(!configured_hooks(&config, name)?.is_empty()
        || matches!(lookup_hook_file(repo, &config, name)?, HookFile::Executable(_)))
}

pub(crate) fn hook_mentions(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    name: HookName,
    words: &[&str],
) -> Result<bool, Error> {
    let config = crate::caller_config::load(Some(repo), policy)?;
    let mentions = |text: &str| words.iter().any(|word| text.contains(word));
    if configured_hooks(&config, name)?.iter().any(|hook| mentions(&hook.command)) {
        return Ok(true);
    }
    let HookFile::Executable(path) = lookup_hook_file(repo, &config, name)? else {
        return Ok(false);
    };
    match hook_text(&path) {
        Ok(text) => Ok(!text.contains('\0') && mentions(&text)),
        Err(error) => {
            tracing::warn!(%error, "the hook could not be read as text");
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

pub(crate) fn run_hook(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    call: HookCall<'_>,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
) -> Result<HookOutcome, Error> {
    let config = crate::caller_config::load(Some(repo), policy)?;
    let mut combined: Option<ProgramOutput> = None;
    let mut start = |configured_by: String, invocation: Invocation<'_>| -> Result<bool, Error> {
        let started = start_hook(repo, policy, &call, (configured_by, invocation), checkpoint);
        let (output, is_started) = match started {
            Ok(output) => (output, true),
            Err(error @ (Error::ProgramMissing { .. } | Error::Git { .. }))
                if call.name.only_reports() =>
            {
                (unstarted(&error), false)
            }
            Err(error) => return Err(error),
        };
        combined = Some(match combined.take() {
            Some(earlier) => joined(earlier, output),
            None => output,
        });
        Ok(is_started)
    };
    for hook in configured_hooks(&config, call.name)? {
        let invocation =
            Invocation::Shell { script: &hook.command, arguments: call.arguments.clone() };
        if !start(hook.key, invocation)? {
            return Ok(outcome(combined, None));
        }
    }
    let ignored = match lookup_hook_file(repo, &config, call.name)? {
        HookFile::Missing => None,
        HookFile::Ignored(path) => Some(path),
        HookFile::Executable(path) => {
            let invocation =
                Invocation::Direct { program: path.as_os_str(), arguments: call.arguments.clone() };
            start(path.to_string_lossy().into_owned(), invocation)?;
            None
        }
    };
    Ok(outcome(combined, ignored))
}

fn outcome(output: Option<ProgramOutput>, ignored: Option<PathBuf>) -> HookOutcome {
    match (output, ignored) {
        (Some(output), _) if !output.status.success() => HookOutcome::Refused(output),
        (output, Some(path)) => HookOutcome::Ignored(IgnoredHook { path, output }),
        (Some(output), None) => HookOutcome::Passed(output),
        (None, None) => HookOutcome::Absent,
    }
}

fn joined(mut earlier: ProgramOutput, mut later: ProgramOutput) -> ProgramOutput {
    earlier.stdout.append(&mut later.stdout);
    earlier.stderr.append(&mut later.stderr);
    earlier.status = ExitStatus::from_raw(earlier.status.into_raw() | later.status.into_raw());
    earlier
}

fn unstarted(error: &Error) -> ProgramOutput {
    ProgramOutput {
        status: ExitStatus::from_raw(START_FAILURE_STATUS),
        stdout: Vec::new(),
        stderr: format!("{error}\n").into_bytes(),
    }
}

fn start_hook(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    call: &HookCall<'_>,
    (configured_by, invocation): (String, Invocation<'_>),
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
) -> Result<ProgramOutput, Error> {
    let directory: &Path = match repo.workdir() {
        Some(workdir) => workdir,
        None => repo.path(),
    };
    let sees_the_index = call.name.sees_the_index();
    let mut environment = HOOK_ENVIRONMENT.with_borrow(Vec::clone);
    environment.extend(sees_the_index.then(|| (EDITOR, OsString::from(NO_EDITOR))));
    environment.extend(call.environment.iter().cloned());
    run(
        repo,
        policy,
        Program {
            role: ProgramRole::Hook,
            configured_by,
            invocation,
            directory,
            environment,
            input: call.input,
            limits: ProgramLimits {
                stdout: HOOK_OUTPUT_LIMIT_BYTES,
                stderr: HOOK_OUTPUT_LIMIT_BYTES,
                time: None,
            },
            force_index_file: sees_the_index,
            merge_stdout_into_stderr: call.name.merges_stdout_into_stderr(),
        },
        checkpoint,
    )
}
