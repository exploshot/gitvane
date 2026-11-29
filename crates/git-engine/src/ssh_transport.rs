use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use git2::{AutotagOption, ObjectType, Oid, Repository};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};
use shared_errors::{Error, PushRejection, TransportCause};

use super::{
    PushTarget, RemoteEndpoint, TransportCheckpointPhase, classify_remote_url, is_fast_forward,
};
use crate::credentials::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, PORT_SEPARATOR, RemoteIdentity,
    RemoteIntent, RemoteScheme, SCHEME_SEPARATOR, SSH_SCHEME, SshTransport, USERINFO_SEPARATOR,
    up_to,
};
use crate::network_timeouts::{NetworkTimeouts, SERVER_TIMEOUT_ENV};
use shared_types::{
    DeleteRemoteBranchOutcome, FetchOutcome, FetchRequest, PushOutcome, PushWarning, RefUpdate,
};

#[path = "ssh_transport/terminal_resume.rs"]
mod terminal_resume;

use terminal_resume::{
    ChildResume, SSH_TRANSPORT_FAILED, child_stopped, handoff_process_group,
    resume_late_terminal_stops, resume_terminal_access_stop,
};

const GIT: &str = "git";
const SSH: &str = "ssh";
const FETCH: &str = "fetch";
const PUSH: &str = "push";
const LS_REMOTE: &str = "ls-remote";
const REMOTE: &str = "remote";
const GET_URL: &str = "get-url";
const GET_URL_FLAG: &str = "--get-url";
const ALL_URLS_FLAG: &str = "--all";
const PUSH_URLS_FLAG: &str = "--push";
const SSH_CONFIG_QUERY: &str = "-G";
const SSH_CONFIG_FILE_FLAG: &str = "-F";
const SSH_CONFIG_USER_FLAG: &str = "-l";
const SSH_CONFIG_PORT_FLAG: &str = "-p";
const SSH_EMPTY_CONFIG: &str = "/dev/null";
const GIT_SSH_COMMAND: &str = "GIT_SSH_COMMAND";
const GIT_SSH: &str = "GIT_SSH";
const CORE_SSH_COMMAND: &str = "core.sshCommand";
const GIT_DIRECTORY_FLAG: &str = "-C";
const GIT_TERMINAL_PROMPT: &str = "GIT_TERMINAL_PROMPT";
const PROMPT_DISABLED: &str = "0";
const CONTROLLING_TERMINAL: &str = "/dev/tty";
const ARGUMENT_END: &str = "--";
const HEADS_FLAG: &str = "--heads";
const TAGS_FLAG: &str = "--tags";
const FORCE_FLAG: &str = "--force";
const FORCE_WITH_LEASE_FLAG: &str = "--force-with-lease=";
const CONFIG_FLAG: &str = "-c";
const HOOKS_PATH_CONFIG: &str = "core.hooksPath";
const PRE_PUSH_HOOK: &str = "pre-push";
const DEFAULT_HOOKS_DIRECTORY: &str = "hooks";
const HOOK_READY_ENV: &str = "GITVANE_HOOK_READY";
const HOOK_ALLOW_ENV: &str = "GITVANE_HOOK_ALLOW";
const HOOK_DENY_ENV: &str = "GITVANE_HOOK_DENY";
const HOOK_DONE_ENV: &str = "GITVANE_HOOK_DONE";
const HOOK_FAILED_ENV: &str = "GITVANE_HOOK_FAILED";
const HOOK_STDERR_ENV: &str = "GITVANE_HOOK_STDERR";
const USER_HOOK_ENV: &str = "GITVANE_USER_PRE_PUSH";
const HOOK_READY_FILE: &str = "ready";
const HOOK_ALLOW_FILE: &str = "allow";
const HOOK_DENY_FILE: &str = "deny";
const HOOK_DONE_FILE: &str = "done";
const HOOK_FAILED_FILE: &str = "failed";
const HOOK_STDERR_FILE: &str = "stderr";
const HOOK_EXECUTABLE_MODE: u32 = 0o700;
const HOOK_EXECUTABLE_BITS: u32 = 0o111;
const NO_PRUNE_FLAG: &str = "--no-prune";
const NO_TAGS_FLAG: &str = "--no-tags";
const EMPTY_REFMAP_FLAG: &str = "--refmap=";
const NO_FETCH_HEAD_FLAG: &str = "--no-write-fetch-head";
const IDENTITY_NONE: &str = "none";
const REPOSITORY_ENVIRONMENT: [&str; 14] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_CONFIG",
    "GIT_PREFIX",
    "GIT_GRAFT_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
];
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const STDERR_LIMIT: usize = 8192;
const STDOUT_LIMIT: usize = 65536;
const READ_CHUNK: usize = 4096;
const READS_PER_POLL: usize = 8;
const STAGING_PREFIX: &str = "refs/gitvane/staging";
const STAGING_LOCK_FILE: &str = "gitvane-staging.lock";
const STAGING_LOCK_MODE: u32 = 0o600;
const STAGING_VALUE: &str = "value";
const TAG_REF_PREFIX: &str = "refs/tags/";
const TAG_GLOB: &str = "refs/tags/*";
const STAGING_TAG_PREFIX: &str = "/tags/";
const GLOB: char = '*';
const REFSPEC_SEPARATOR: char = ':';
const FORCE_PREFIX: char = '+';
const NEGATIVE_PREFIX: char = '^';
const STAGING_FAILED: &str = "SSH fetch staging failed";
const TIMEOUT_CONFIGURATION_INVALID: &str = "SSH command timeout is invalid";
const PASSWD_BUFFER_BYTES: usize = 16384;
const SSH_IDENTITY_UNAVAILABLE: &str = "configured SSH identity is missing or unreadable";
const SSH_CONFIG_UNAVAILABLE: &str = "SSH configuration could not be resolved";
const SSH_LOCAL_USER_UNAVAILABLE: &str = "local account name could not be resolved";
const TRANSPORT_PROGRAM_MISSING: &str = "SSH transport program was not found";
const SSH_HOOK_GATE_INACCESSIBLE: &str = "SSH push hook checkpoint is not accessible";
const SSH_ADVERTISEMENT_INVALID: &str = "SSH remote advertised an invalid branch";
const SSH_REF_SNAPSHOT_FAILED: &str = "SSH reference snapshot failed";
const SSH_OUTPUT_LIMIT: &str = "SSH command output exceeded the limit";
const SSH_COMMAND_TIMEOUT: &str = "SSH transport command timed out";
const SSH_COMMAND_CANCELLED: &str = "SSH transport command cancelled";
const SSH_HOOK_GATE_FAILED: &str = "SSH push hook checkpoint failed";
const NON_FAST_FORWARD: &str = "non-fast-forward";
const FETCH_FIRST: &str = "fetch first";
const AUTHENTICATION_DENIED: &str = "permission denied";
const PUBLIC_KEY_DENIED: &str = "publickey";
const COULD_NOT_RESOLVE_HOST: &str = "could not resolve hostname";
const NETWORK_UNREACHABLE: &str = "network is unreachable";
const NO_ROUTE_TO_HOST: &str = "no route to host";
const CONNECTION_REFUSED: &str = "connection refused";
const CONNECTION_TIMED_OUT: &str = "connection timed out";
const PRE_RECEIVE_HOOK_DECLINED: &str = "pre-receive hook declined";
const REMOTE_REJECTED: &str = "remote rejected";
const SSH_IDENTITY_KEY: &str = "identityfile ";
const MAX_SSH_CONFIG_BYTES: u64 = 64 * 1024;
const MAX_ADVERTISEMENT_BYTES: u64 = 4096;
const SSH_AGENT_VARIABLE: &str = "SSH_AUTH_SOCK";
const SSH_BATCH_COMMAND: &str = "ssh -o BatchMode=yes";
const STDERR_DETAIL_LIMIT: usize = 200;
const STDERR_REDACTED: &str = "<redacted>";
const STDERR_BOILERPLATE: [&str; 5] = [
    "could not read from remote repository",
    "please make sure you have the correct access rights",
    "and the repository exists",
    "the remote end hung up unexpectedly",
    "failed to push some refs",
];
const STDERR_URL_MARKER: &str = "://";
const STDERR_ACCOUNT_MARKER: char = '@';
const STDERR_LABEL_MARKER: char = ':';
const STDERR_HOST_MARKER: char = '.';
const STDERR_HOME_ALIAS: &str = "~";
const STDERR_TRIMMED: [char; 5] = ['.', ',', ';', '"', '\''];
const STDERR_TOKEN_MIN_LEN: usize = 24;
const STDERR_TOKEN_EXTRA: [char; 4] = ['-', '_', '+', '='];
const FORMAT_CHARACTER_RANGES: [(u32, u32); 14] = [
    (0xAD, 0xAD),
    (0x600, 0x605),
    (0x61C, 0x61C),
    (0x6DD, 0x6DD),
    (0x70F, 0x70F),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
];
const GIT_SSH_VARIANT: &str = "GIT_SSH_VARIANT";
const OPENSSH_VARIANT: &str = "ssh";
const NO_FOLLOW_TAGS_FLAG: &str = "--no-follow-tags";
const PROGRESS_FLAG: &str = "--progress";
const HOST_KEY_VERIFICATION_FAILED: &str = "host key verification failed";
const HOST_IDENTIFICATION_CHANGED: &str = "remote host identification has changed";
const REPOSITORY_NOT_FOUND: &str = "repository not found";
const NO_SUCH_REMOTE: &str = "no such remote";
const REMOTE_STDERR_PREFIX: &str = "remote:";
const SSH_HOSTNAME_KEY: &str = "hostname ";
const SSH_USER_KEY: &str = "user ";
const SSH_PORT_KEY: &str = "port ";
const SSH_IDENTITY_EXPANSION_PREFIX: &str = "${";
const SSH_TOKEN_MARKER: char = '%';
const SSH_TOKEN_HOST: char = 'h';
const SSH_TOKEN_ORIGINAL_HOST: char = 'n';
const SSH_TOKEN_REMOTE_USER: char = 'r';
const SSH_TOKEN_PORT: char = 'p';
const SSH_TOKEN_HOME: char = 'd';
const SSH_HOME_PREFIX: &str = "~/";
const SSH_USER_HOME_PREFIX: char = '~';
const CONFIG_ASSIGNMENT: &str = "=";
const MULTIPLE_PUSH_URLS_UNSUPPORTED: &str = "SSH push has multiple configured push URLs";
const HOOK_GATE_PREFIX: &str = "gitvane-hook-";
const HOOK_GATE_LOCK_FILE: &str = "owner.lock";
const HOOK_GATE_SWEEP_LOCK_FILE: &str = "gitvane-hook-sweep.lock";
const HOOK_GATE_NAME_SEPARATOR: char = '-';
const LEGACY_HOOK_SUFFIX_LENGTH: usize = 6;
const SSH_REMOTE_URL_INVALID: &str = "SSH remote URL configuration is invalid";
const SSH_FETCH_BUSY: &str = "SSH fetch staging is busy";
const SSH_COMMAND_STOPPED: &str = "SSH transport command stopped";
const REMOTE_URL_LINE_END: char = '\n';
const REMOTE_CONFIG_PREFIX: &str = "remote.";
const UPLOAD_PACK_CONFIG_SUFFIX: &str = ".uploadpack";
const UPLOAD_PACK_FLAG: &str = "--upload-pack=";
const ADVERTISEMENT_SEPARATOR: char = '\t';
const PATH_SEPARATOR: char = '/';
const STAGING_LOCK_WAIT: Duration = Duration::from_secs(15);

pub(super) fn is_ssh(url: &str) -> Result<bool, Error> {
    Ok(
        matches!(classify_remote_url(url)?, RemoteEndpoint::Network(identity) if identity.scheme() == RemoteScheme::Ssh),
    )
}

#[derive(Clone, Copy)]
pub(super) struct TransportTarget<'a> {
    pub(super) repo_path: &'a str,
    pub(super) url: &'a str,
    pub(super) environment: crate::GitEnvironmentPolicy,
}

pub(super) struct FetchControl<'a> {
    pub(super) tag_policy: AutotagOption,
    pub(super) cancelled: &'a dyn Fn() -> bool,
    pub(super) checkpoint: Option<&'a dyn Fn(TransportCheckpointPhase) -> Result<(), Error>>,
    pub(super) source: &'a dyn CredentialSource,
}

pub(super) fn effective_fetch_url(
    repo_path: &str,
    remote_name: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<String, Error> {
    let urls = match configured_urls(repo_path, remote_name, false, environment) {
        Ok(urls) => urls,
        Err(Error::Git { operation: REMOTE, detail })
            if environment == crate::GitEnvironmentPolicy::HonourCaller
                && detail == NO_SUCH_REMOTE =>
        {
            let mut command = git(repo_path, false, &SshTransport::UserConfig, environment)?;
            command.arg(LS_REMOTE).arg(GET_URL_FLAG).arg(ARGUMENT_END).arg(remote_name);
            let output = run_url_lookup(&mut command, LS_REMOTE)?;
            parse_urls(output.stdout)?
        }
        Err(error) => return Err(error),
    };
    urls.into_iter().next().ok_or(Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID })
}

pub(super) fn effective_push_url(
    repo_path: &str,
    remote_name: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<String, Error> {
    let urls = configured_urls(repo_path, remote_name, true, environment)?;
    if urls.len() != 1 {
        return Err(Error::RemoteTransport { reason: MULTIPLE_PUSH_URLS_UNSUPPORTED });
    }
    urls.into_iter().next().ok_or(Error::RemoteTransport { reason: MULTIPLE_PUSH_URLS_UNSUPPORTED })
}

fn configured_urls(
    repo_path: &str,
    remote_name: &str,
    push: bool,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Vec<String>, Error> {
    let mut command = git(repo_path, false, &SshTransport::UserConfig, environment)?;
    command.arg(REMOTE).arg(GET_URL).arg(ALL_URLS_FLAG);
    if push {
        command.arg(PUSH_URLS_FLAG);
    }
    command.arg(ARGUMENT_END).arg(remote_name);
    let output = run_url_lookup(&mut command, REMOTE)?;
    if push && output.stdout.iter().all(|byte| *byte == b'\n') {
        return configured_urls(repo_path, remote_name, false, environment);
    }
    parse_urls(output.stdout)
}

fn run_url_lookup(command: &mut Command, operation: &'static str) -> Result<Output, Error> {
    let output = command.stdin(Stdio::null()).output().map_err(|_| transport_failed())?;
    if !output.status.success() {
        return Err(classify_failure(operation, &output.stderr));
    }
    Ok(output)
}

fn parse_urls(stdout: Vec<u8>) -> Result<Vec<String>, Error> {
    let urls = String::from_utf8(stdout)
        .map_err(|_| Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID })?;
    if !urls.ends_with(REMOTE_URL_LINE_END) {
        return Err(Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID });
    }
    urls.lines()
        .map(|url| {
            if url.is_empty() || url.chars().any(char::is_control) {
                return Err(Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID });
            }
            Ok(url.to_owned())
        })
        .collect()
}

pub(super) fn fetch(
    repo: &Repository,
    target: TransportTarget<'_>,
    refspecs: &[String],
    request: &FetchRequest,
    control: FetchControl<'_>,
) -> Result<(FetchOutcome, bool), Error> {
    let FetchControl { tag_policy, cancelled, checkpoint, source } = control;
    let TransportTarget { repo_path, url, environment } = target;
    let remote_name = &request.remote_name;
    let outcome = || FetchOutcome { remote_name: remote_name.to_owned(), updates: Vec::new() };
    if cancelled() {
        return Ok((outcome(), false));
    }
    let policy = authorize(source, url, RemoteIntent::Fetch)?;
    if matches!(&policy, SshTransport::UserConfig) {
        prepare(repo, url)?;
    }
    let _staging_lock = lock_staging(repo)?;
    remove_stale_staging(repo)?;
    let interactive = source.interactive_credentials();
    let before = references(repo)?;
    let mut nonce = [0_u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| Error::RemoteTransport { reason: STAGING_FAILED })?;
    let stage = format!("{STAGING_PREFIX}{PATH_SEPARATOR}{:032x}", u128::from_ne_bytes(nonce));
    if !staged_references(repo, &stage)?.is_empty() {
        return Err(Error::RemoteTransport { reason: STAGING_FAILED });
    }
    let mappings = staged_refspecs(&stage, refspecs)?;
    let mut command = git(repo_path, interactive, &policy, environment)?;
    command
        .arg(FETCH)
        .arg(PROGRESS_FLAG)
        .arg(NO_PRUNE_FLAG)
        .arg(NO_TAGS_FLAG)
        .arg(NO_FETCH_HEAD_FLAG)
        .arg(EMPTY_REFMAP_FLAG);
    command.arg(ARGUMENT_END).arg(remote_name);
    command.args(mappings.iter().map(|mapping| &mapping.fetch_refspec));
    command.args(refspecs.iter().filter(|refspec| refspec.starts_with(NEGATIVE_PREFIX)));
    if tag_policy != AutotagOption::None {
        command.arg(format!(
            "{FORCE_PREFIX}{TAG_GLOB}{REFSPEC_SEPARATOR}{stage}{STAGING_TAG_PREFIX}{GLOB}"
        ));
    }
    let progress = || {
        if let Some(checkpoint) = checkpoint {
            checkpoint(TransportCheckpointPhase::BeforeDispatch)?;
        }
        Ok(())
    };
    let transfer = run(&mut command, FETCH, cancelled, Some(&progress), interactive, None)
        .map_err(|error| classify_network_error(error, url));
    if let Err(error) = transfer {
        remove_staging(repo, &stage)?;
        if cancelled() {
            return Ok((outcome(), false));
        }
        return Err(error);
    }
    source.authenticated();
    if cancelled() {
        remove_staging(repo, &stage)?;
        return Ok((outcome(), false));
    }
    let publication = (|| {
        if let Some(checkpoint) = checkpoint {
            checkpoint(TransportCheckpointPhase::FetchBeforeTipUpdate)?;
            checkpoint(TransportCheckpointPhase::FetchBeforeTipUpdate)?;
        }
        publish_staging(repo, &stage, &mappings, request.prune, tag_policy)
    })();
    remove_staging(repo, &stage)?;
    publication?;
    let after = references(repo)?;
    let mut updates: Vec<RefUpdate> = after
        .iter()
        .filter_map(|(ref_name, new_oid)| {
            let old_oid = match before.get(ref_name) {
                Some(old_oid) if old_oid == new_oid => return None,
                Some(old_oid) => old_oid.to_string(),
                None => Oid::ZERO_SHA1.to_string(),
            };
            Some(RefUpdate { ref_name: ref_name.clone(), old_oid, new_oid: new_oid.to_string() })
        })
        .collect();
    for (ref_name, old_oid) in before {
        if !after.contains_key(&ref_name) {
            updates.push(RefUpdate {
                ref_name,
                old_oid: old_oid.to_string(),
                new_oid: Oid::ZERO_SHA1.to_string(),
            });
        }
    }
    Ok((FetchOutcome { remote_name: remote_name.to_owned(), updates }, true))
}

struct StagedMapping {
    prefix: String,
    destination: Option<String>,
    fetch_refspec: String,
    forced: bool,
    wildcard: bool,
}

fn staged_refspecs(stage: &str, refspecs: &[String]) -> Result<Vec<StagedMapping>, Error> {
    refspecs
        .iter()
        .filter(|refspec| !refspec.starts_with(NEGATIVE_PREFIX))
        .enumerate()
        .map(|(index, refspec)| {
            let (forced, body) = match refspec.strip_prefix(FORCE_PREFIX) {
                Some(body) => (true, body),
                None => (false, refspec.as_str()),
            };
            let (source, destination) = match body.split_once(REFSPEC_SEPARATOR) {
                Some((source, destination)) => (source, Some(destination.to_owned())),
                None => (body, None),
            };
            let wildcard = source.ends_with(GLOB);
            let prefix = format!("{stage}{PATH_SEPARATOR}{index}{PATH_SEPARATOR}");
            let staged = if wildcard {
                format!("{prefix}{GLOB}")
            } else {
                format!("{prefix}{STAGING_VALUE}")
            };
            Ok(StagedMapping {
                prefix,
                destination,
                fetch_refspec: format!("{FORCE_PREFIX}{source}{REFSPEC_SEPARATOR}{staged}"),
                forced,
                wildcard,
            })
        })
        .collect()
}

fn staged_references(repo: &Repository, stage: &str) -> Result<BTreeMap<String, Oid>, Error> {
    let all = references(repo)?;
    let prefix = format!("{stage}{PATH_SEPARATOR}");
    Ok(all.into_iter().filter(|(name, _)| name.starts_with(&prefix)).collect())
}

fn remove_staging(repo: &Repository, stage: &str) -> Result<(), Error> {
    for (name, _) in staged_references(repo, stage)? {
        let mut reference = repo.find_reference(&name).map_err(|_| transport_failed())?;
        reference.delete().map_err(|_| transport_failed())?;
    }
    Ok(())
}

fn remove_stale_staging(repo: &Repository) -> Result<(), Error> {
    let prefix = format!("{STAGING_PREFIX}{PATH_SEPARATOR}");
    for (name, _) in references(repo)?.into_iter().filter(|(name, _)| name.starts_with(&prefix)) {
        let mut reference = repo.find_reference(&name).map_err(|_| transport_failed())?;
        reference.delete().map_err(|_| transport_failed())?;
    }
    Ok(())
}

fn try_lock_staging(repo: &Repository) -> Result<Option<File>, Error> {
    let path = repo.commondir().join(STAGING_LOCK_FILE);
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(STAGING_LOCK_MODE)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| Error::RemoteTransport { reason: STAGING_FAILED })?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == -1 {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::WouldBlock {
            return Ok(None);
        }
        return Err(Error::RemoteTransport { reason: STAGING_FAILED });
    }
    Ok(Some(lock))
}

fn lock_staging(repo: &Repository) -> Result<File, Error> {
    let started = Instant::now();
    loop {
        if let Some(lock) = try_lock_staging(repo)? {
            return Ok(lock);
        }
        if started.elapsed() >= STAGING_LOCK_WAIT {
            return Err(Error::RemoteTransport { reason: SSH_FETCH_BUSY });
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn sweep_stale_staging_if_idle(repo: &Repository) -> Result<(), Error> {
    if let Some(_lock) = try_lock_staging(repo)? {
        remove_stale_staging(repo)?;
    }
    Ok(())
}

fn publish_staging(
    repo: &Repository,
    stage: &str,
    mappings: &[StagedMapping],
    prune: bool,
    tag_policy: AutotagOption,
) -> Result<(), Error> {
    let staged = staged_references(repo, stage)?;
    let before = references(repo)?;
    let mut desired = BTreeMap::new();
    let mut prune_prefixes = Vec::new();
    let mut prune_exact = Vec::new();
    for mapping in mappings {
        let Some(destination) = &mapping.destination else { continue };
        let destination_prefix = destination.trim_end_matches(GLOB);
        if mapping.wildcard && prune {
            prune_prefixes.push(destination_prefix.to_owned());
        } else if prune && !staged.contains_key(&format!("{}{STAGING_VALUE}", mapping.prefix)) {
            prune_exact.push(destination.clone());
        }
        for (name, oid) in &staged {
            let Some(suffix) = name.strip_prefix(&mapping.prefix) else { continue };
            if !mapping.wildcard && suffix != STAGING_VALUE {
                continue;
            }
            let target = if mapping.wildcard {
                format!("{destination_prefix}{suffix}")
            } else {
                destination.clone()
            };
            if let Some(old_oid) = before.get(&target)
                && *old_oid != *oid
                && !mapping.forced
                && !is_fast_forward(repo, *oid, *old_oid)?
            {
                return Err(Error::RemoteTransport { reason: STAGING_FAILED });
            }
            desired.insert(target, *oid);
        }
    }
    if tag_policy != AutotagOption::None {
        let tag_prefix = format!("{stage}{STAGING_TAG_PREFIX}");
        for (name, oid) in &staged {
            if let Some(suffix) = name.strip_prefix(&tag_prefix) {
                if tag_policy == AutotagOption::Auto
                    && !tag_follows_fetched_commit(repo, *oid, &desired)?
                {
                    continue;
                }
                let target = format!("{TAG_REF_PREFIX}{suffix}");
                if before.get(&target).is_some_and(|existing| *existing != *oid) {
                    return Err(Error::RemoteTransport { reason: STAGING_FAILED });
                }
                desired.insert(target, *oid);
            }
        }
    }
    for prefix in prune_prefixes {
        for name in before.keys().filter(|name| name.starts_with(&prefix)) {
            if !desired.contains_key(name) {
                let mut reference = repo.find_reference(name).map_err(|_| transport_failed())?;
                reference.delete().map_err(|_| transport_failed())?;
            }
        }
    }
    for name in prune_exact {
        if before.contains_key(&name) && !desired.contains_key(&name) {
            let mut reference = repo.find_reference(&name).map_err(|_| transport_failed())?;
            reference.delete().map_err(|_| transport_failed())?;
        }
    }
    for (name, oid) in desired {
        repo.reference(&name, oid, true, FETCH).map_err(|_| transport_failed())?;
    }
    Ok(())
}

fn tag_follows_fetched_commit(
    repo: &Repository,
    tag_oid: Oid,
    fetched: &BTreeMap<String, Oid>,
) -> Result<bool, Error> {
    let object = repo.find_object(tag_oid, None).map_err(|_| transport_failed())?;
    let commit = match object.peel(ObjectType::Commit) {
        Ok(commit) => commit,
        Err(error) if error.code() == git2::ErrorCode::Peel => return Ok(false),
        Err(_) => return Err(transport_failed()),
    };
    for (name, head) in fetched {
        if name.starts_with(TAG_REF_PREFIX) {
            continue;
        }
        if *head == commit.id()
            || repo.graph_descendant_of(*head, commit.id()).map_err(|_| transport_failed())?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

struct HookGate {
    directory: tempfile::TempDir,
    _lock: File,
    completed: Cell<bool>,
}

impl HookGate {
    fn new(repo: &Repository) -> Result<Self, Error> {
        let sweep_lock = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(STAGING_LOCK_MODE)
            .custom_flags(libc::O_NOFOLLOW)
            .open(repo.commondir().join(HOOK_GATE_SWEEP_LOCK_FILE))
            .map_err(|_| hook_gate_failed())?;
        if unsafe { libc::flock(sweep_lock.as_raw_fd(), libc::LOCK_EX) } == -1 {
            return Err(hook_gate_failed());
        }
        sweep_stale_hook_gates(repo)?;
        let prefix = format!("{HOOK_GATE_PREFIX}{}{HOOK_GATE_NAME_SEPARATOR}", std::process::id());
        let directory = tempfile::Builder::new()
            .prefix(&prefix)
            .tempdir_in(repo.commondir())
            .map_err(|_| hook_gate_failed())?;
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(STAGING_LOCK_MODE)
            .open(directory.path().join(HOOK_GATE_LOCK_FILE))
            .map_err(|_| hook_gate_failed())?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == -1 {
            return Err(hook_gate_failed());
        }
        let hook = directory.path().join(PRE_PUSH_HOOK);
        let hook_poll_seconds = POLL_INTERVAL.as_secs_f64();
        let script = format!(
            "#!/bin/sh\n: > \"${HOOK_READY_ENV}\"\nwhile [ ! -e \"${HOOK_ALLOW_ENV}\" ]; do\n  if [ -e \"${HOOK_DENY_ENV}\" ]; then exit 1; fi\n  sleep {hook_poll_seconds}\ndone\nif [ -n \"${USER_HOOK_ENV}\" ]; then \"${USER_HOOK_ENV}\" \"$@\" >{SSH_EMPTY_CONFIG} 2>\"${HOOK_STDERR_ENV}\" || {{ : > \"${HOOK_FAILED_ENV}\"; exit 1; }}; fi\n: > \"${HOOK_DONE_ENV}\"\nexit 0\n"
        );
        std::fs::write(&hook, script).map_err(|_| hook_gate_failed())?;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(HOOK_EXECUTABLE_MODE))
            .map_err(|_| hook_gate_failed())?;
        let gate = Self { directory, _lock: lock, completed: Cell::new(false) };
        Ok(gate)
    }

    fn configure(
        &self,
        repo: &Repository,
        command: &mut Command,
        environment: crate::GitEnvironmentPolicy,
        skip_user_hook: bool,
    ) -> Result<Option<PushWarning>, Error> {
        let (user_hook, warning) = user_pre_push_hook(repo, environment)?;
        let user_hook = if skip_user_hook { None } else { user_hook };
        let mut hooks_path = OsString::from(HOOKS_PATH_CONFIG);
        hooks_path.push(CONFIG_ASSIGNMENT);
        hooks_path.push(self.directory.path().as_os_str());
        command.arg(CONFIG_FLAG).arg(hooks_path);
        command.env(HOOK_READY_ENV, self.directory.path().join(HOOK_READY_FILE));
        command.env(HOOK_ALLOW_ENV, self.directory.path().join(HOOK_ALLOW_FILE));
        command.env(HOOK_DENY_ENV, self.directory.path().join(HOOK_DENY_FILE));
        command.env(HOOK_DONE_ENV, self.directory.path().join(HOOK_DONE_FILE));
        command.env(HOOK_FAILED_ENV, self.directory.path().join(HOOK_FAILED_FILE));
        command.env(HOOK_STDERR_ENV, self.directory.path().join(HOOK_STDERR_FILE));
        if let Some(user_hook) = user_hook {
            command.env(USER_HOOK_ENV, user_hook);
        } else {
            command.env_remove(USER_HOOK_ENV);
        }
        Ok(warning)
    }

    fn poll(
        &self,
        checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    ) -> Result<(), Error> {
        checkpoint(TransportCheckpointPhase::BeforeDispatch)?;
        if !self.completed.get() && self.directory.path().join(HOOK_READY_FILE).exists() {
            checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
            checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
            std::fs::write(self.directory.path().join(HOOK_ALLOW_FILE), b"")
                .map_err(|_| hook_gate_failed())?;
            self.completed.set(true);
        }
        Ok(())
    }

    fn deny(&self) -> Result<(), Error> {
        std::fs::write(self.directory.path().join(HOOK_DENY_FILE), b"")
            .map_err(|_| hook_gate_failed())
    }

    fn running_user_hook(&self) -> bool {
        self.completed.get() && !self.directory.path().join(HOOK_DONE_FILE).exists()
    }

    fn user_hook_failed(&self) -> bool {
        self.directory.path().join(HOOK_FAILED_FILE).exists()
    }

    fn user_hook_stderr(&self) -> Result<String, Error> {
        let file = File::open(self.directory.path().join(HOOK_STDERR_FILE))
            .map_err(|_| hook_gate_failed())?;
        crate::command_failure::bounded_hook_output(file).map_err(|_| hook_gate_failed())
    }
}

fn sweep_stale_hook_gates(repo: &Repository) -> Result<(), Error> {
    for entry in std::fs::read_dir(repo.commondir()).map_err(|_| hook_gate_failed())? {
        let entry = entry.map_err(|_| hook_gate_failed())?;
        if !entry.file_type().map_err(|_| hook_gate_failed())?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str().and_then(|name| name.strip_prefix(HOOK_GATE_PREFIX)) else {
            continue;
        };
        let recognized = match name.split_once(HOOK_GATE_NAME_SEPARATOR) {
            Some((owner, suffix)) => {
                !owner.is_empty()
                    && owner.bytes().all(|byte| byte.is_ascii_digit())
                    && !suffix.is_empty()
                    && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
            }
            None => {
                name.len() == LEGACY_HOOK_SUFFIX_LENGTH
                    && name.bytes().all(|byte| byte.is_ascii_alphanumeric())
            }
        };
        if !recognized {
            continue;
        }
        let metadata = entry.metadata().map_err(|_| hook_gate_failed())?;
        if metadata.uid() != unsafe { libc::geteuid() } {
            continue;
        }
        let lock = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(entry.path().join(HOOK_GATE_LOCK_FILE))
        {
            Ok(lock) => lock,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                return Err(hook_gate_inaccessible());
            }
            Err(_) => return Err(hook_gate_failed()),
        };
        if !lock.metadata().map_err(|_| hook_gate_failed())?.is_file() {
            continue;
        }
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == -1 {
            match std::io::Error::last_os_error().kind() {
                std::io::ErrorKind::WouldBlock => continue,
                std::io::ErrorKind::PermissionDenied => return Err(hook_gate_inaccessible()),
                _ => return Err(hook_gate_failed()),
            }
        }
        match std::fs::remove_dir_all(entry.path()) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                return Err(hook_gate_inaccessible());
            }
            Err(_) => return Err(hook_gate_failed()),
        }
    }
    Ok(())
}

fn hook_gate_failed() -> Error {
    Error::RemoteTransport { reason: SSH_HOOK_GATE_FAILED }
}

fn hook_gate_inaccessible() -> Error {
    Error::RemoteTransport { reason: SSH_HOOK_GATE_INACCESSIBLE }
}

fn repository_directory(repo: &Repository) -> Result<&Path, Error> {
    if repo.is_bare() {
        return Ok(repo.path());
    }
    repo.workdir().ok_or_else(transport_failed)
}

fn user_pre_push_hook(
    repo: &Repository,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(Option<PathBuf>, Option<PushWarning>), Error> {
    let hooks = match crate::git_environment::configured_hooks_path(repo, environment)? {
        Some(path) => path,
        None => repo.commondir().join(DEFAULT_HOOKS_DIRECTORY),
    };
    let hooks = if hooks.is_absolute() { hooks } else { repository_directory(repo)?.join(hooks) };
    let hook = hooks.join(PRE_PUSH_HOOK);
    match std::fs::metadata(&hook) {
        Ok(metadata)
            if metadata.is_file() && metadata.permissions().mode() & HOOK_EXECUTABLE_BITS != 0 =>
        {
            Ok((Some(hook), None))
        }
        Ok(metadata) if metadata.is_file() => {
            Ok((None, crate::pre_push_hook::ignored_hook(repo, &hook)?))
        }
        Ok(_) => Ok((None, None)),
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                || error.raw_os_error() == Some(libc::ENOTDIR) =>
        {
            Ok((None, None))
        }
        Err(_) => Err(hook_gate_failed()),
    }
}

fn run_push(
    gate: &HookGate,
    remote_name: &str,
    command: &mut Command,
    interactive: bool,
    expect_hook: bool,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
) -> Result<(), Error> {
    let fence = || gate.poll(checkpoint);
    let result = run(command, PUSH, &|| false, Some(&fence), interactive, Some(gate));
    if result.is_err() {
        gate.deny()?;
    }
    if gate.user_hook_failed() {
        return Err(Error::PushHookRejected {
            remote_name: remote_name.to_owned(),
            hook: PRE_PUSH_HOOK.to_owned(),
            stderr: gate.user_hook_stderr()?,
        });
    }
    result?;
    if expect_hook && !gate.completed.get() {
        return Err(hook_gate_failed());
    }
    Ok(())
}

pub(super) struct PushRefs<'a> {
    pub(super) local_oid: Oid,
    pub(super) source_ref: &'a str,
    pub(super) destination_ref: &'a str,
    pub(super) is_tag: bool,
}

struct AdvertisedRef<'a> {
    name: &'a str,
    is_tag: bool,
}

pub(super) fn push(
    repo: &Repository,
    target: TransportTarget<'_>,
    remote_name: &str,
    push_target: PushTarget<'_>,
    refs: PushRefs<'_>,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    source: &dyn CredentialSource,
) -> Result<PushOutcome, Error> {
    let TransportTarget { repo_path, url, environment } = target;
    let PushRefs { local_oid, source_ref, destination_ref, is_tag } = refs;
    let branch_name = push_target.destination_branch;
    let (policy, interactive, advertised_oid) = advertise_prepared(
        repo,
        target,
        remote_name,
        AdvertisedRef { name: destination_ref, is_tag },
        RemoteIntent::Push,
        source,
    )?;
    if push_target.expected_oid.is_some() && advertised_oid != push_target.expected_oid {
        return Err(Error::PushRejected {
            remote_name: remote_name.to_owned(),
            rejections: vec![PushRejection {
                ref_name: destination_ref.to_owned(),
                reason: super::PUSH_EXPECTED_OID_MISMATCH.to_owned(),
            }],
        });
    }
    if is_tag {
        if let Some(remote_oid) = advertised_oid {
            if remote_oid == local_oid {
                return Ok(PushOutcome {
                    remote_name: remote_name.to_owned(),
                    branch_name: branch_name.to_owned(),
                    local_oid: local_oid.to_string(),
                    advertised_remote_oid: Some(remote_oid.to_string()),
                    remote_oid: remote_oid.to_string(),
                    warnings: Vec::new(),
                });
            }
            if !push_target.force {
                return Err(Error::PushRejected {
                    remote_name: remote_name.to_owned(),
                    rejections: vec![PushRejection {
                        ref_name: destination_ref.to_owned(),
                        reason: super::PUSH_TAG_ALREADY_EXISTS.to_owned(),
                    }],
                });
            }
        }
    } else if let Some(remote_oid) = advertised_oid
        && !push_target.force
        && push_target.expected_oid.is_none()
        && !is_fast_forward(repo, local_oid, remote_oid)?
    {
        return Err(Error::PushNonFastForward {
            remote_name: remote_name.to_owned(),
            branch_name: branch_name.to_owned(),
            remote_oid: Some(remote_oid.to_string()),
            local_oid: local_oid.to_string(),
        });
    }
    let up_to_date = advertised_oid == Some(local_oid);
    if up_to_date {
        checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
    }
    let mut command = git(repo_path, interactive, &policy, environment)?;
    let gate = HookGate::new(repo)?;
    let warning = gate.configure(repo, &mut command, environment, push_target.no_verify)?;
    command.arg(PUSH).arg(NO_FOLLOW_TAGS_FLAG).arg(PROGRESS_FLAG);
    if push_target.force && push_target.expected_oid.is_none() {
        command.arg(FORCE_FLAG);
    }
    if let Some(expected_oid) = push_target.expected_oid {
        command.arg(format!(
            "{FORCE_WITH_LEASE_FLAG}{destination_ref}{REFSPEC_SEPARATOR}{expected_oid}"
        ));
    }
    command
        .arg(ARGUMENT_END)
        .arg(remote_name)
        .arg(format!("{source_ref}{REFSPEC_SEPARATOR}{destination_ref}"));
    let expect_hook = !up_to_date;
    run_push(&gate, remote_name, &mut command, interactive, expect_hook, checkpoint).map_err(
        |error| {
            classify_push_error(
                error,
                url,
                remote_name,
                branch_name,
                destination_ref,
                local_oid,
                advertised_oid,
            )
        },
    )?;
    Ok(PushOutcome {
        remote_name: remote_name.to_owned(),
        branch_name: branch_name.to_owned(),
        local_oid: local_oid.to_string(),
        advertised_remote_oid: advertised_oid.map(|oid| oid.to_string()),
        remote_oid: local_oid.to_string(),
        warnings: warning.into_iter().collect(),
    })
}

fn advertise_prepared(
    repo: &Repository,
    target: TransportTarget<'_>,
    remote_name: &str,
    advertised_ref: AdvertisedRef<'_>,
    intent: RemoteIntent,
    source: &dyn CredentialSource,
) -> Result<(SshTransport, bool, Option<Oid>), Error> {
    let policy = authorize(source, target.url, intent)?;
    if matches!(&policy, SshTransport::UserConfig) {
        prepare(repo, target.url)?;
    }
    if intent == RemoteIntent::Push {
        sweep_stale_staging_if_idle(repo)?;
    }
    let interactive = source.interactive_credentials();
    let observed = advertised(repo, target, remote_name, advertised_ref, interactive, &policy)?;
    source.authenticated();
    Ok((policy, interactive, observed))
}

pub(super) fn tip(
    repo: &Repository,
    target: TransportTarget<'_>,
    remote_name: &str,
    branch_ref: &str,
    source: &dyn CredentialSource,
) -> Result<Option<Oid>, Error> {
    let (_, _, observed) = advertise_prepared(
        repo,
        target,
        remote_name,
        AdvertisedRef { name: branch_ref, is_tag: false },
        RemoteIntent::Push,
        source,
    )?;
    Ok(observed)
}

pub(super) fn delete(
    repo: &Repository,
    target: TransportTarget<'_>,
    remote_name: &str,
    branch_ref: &str,
    expected_oid: Option<Oid>,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    source: &dyn CredentialSource,
) -> Result<DeleteRemoteBranchOutcome, Error> {
    let TransportTarget { repo_path, url, environment } = target;
    let branch_name = branch_ref
        .strip_prefix(crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX)
        .ok_or(Error::RemoteTransport { reason: STAGING_FAILED })?;
    let (policy, interactive, observed) = advertise_prepared(
        repo,
        target,
        remote_name,
        AdvertisedRef { name: branch_ref, is_tag: false },
        RemoteIntent::Push,
        source,
    )?;
    if let Some(expected) = expected_oid
        && observed != Some(expected)
    {
        return Err(Error::RemoteBranchDeleteRefused {
            remote_name: remote_name.to_owned(),
            branch_name: branch_name.to_owned(),
            expected_remote_oid: expected.to_string(),
            advertised_remote_oid: observed.map(|oid| oid.to_string()),
        });
    }
    let deleted_oid = observed
        .ok_or_else(|| Error::GitRefNotFound { operation: PUSH, git_ref: branch_ref.to_owned() })?;
    let mut command = git(repo_path, interactive, &policy, environment)?;
    let gate = HookGate::new(repo)?;
    let warning = gate.configure(repo, &mut command, environment, false)?;
    command.arg(PUSH).arg(NO_FOLLOW_TAGS_FLAG).arg(PROGRESS_FLAG);
    command.arg(format!("{FORCE_WITH_LEASE_FLAG}{branch_ref}{REFSPEC_SEPARATOR}{deleted_oid}"));
    command.arg(ARGUMENT_END).arg(remote_name).arg(format!("{REFSPEC_SEPARATOR}{branch_ref}"));
    if let Err(error) = run_push(&gate, remote_name, &mut command, interactive, true, checkpoint) {
        if matches!(&error, Error::Git { .. } | Error::RemoteTransport { .. }) {
            let current_oid = advertised(
                repo,
                target,
                remote_name,
                AdvertisedRef { name: branch_ref, is_tag: false },
                interactive,
                &policy,
            )?;
            if current_oid != Some(deleted_oid) {
                return Err(Error::RemoteBranchDeleteRefused {
                    remote_name: remote_name.to_owned(),
                    branch_name: branch_name.to_owned(),
                    expected_remote_oid: deleted_oid.to_string(),
                    advertised_remote_oid: current_oid.map(|oid| oid.to_string()),
                });
            }
        }
        return Err(classify_push_error(
            error,
            url,
            remote_name,
            branch_name,
            branch_ref,
            deleted_oid,
            observed,
        ));
    }
    let mut warnings: Vec<_> = warning.into_iter().collect();
    if !matches!(
        super::tracking_refs_match(repo, remote_name, branch_ref, None, environment),
        Ok(true)
    ) {
        warnings.push(PushWarning::TrackingRefStale);
    }
    Ok(DeleteRemoteBranchOutcome {
        remote_name: remote_name.to_owned(),
        branch_name: branch_name.to_owned(),
        deleted_remote_oid: deleted_oid.to_string(),
        warnings,
    })
}

fn authorize(
    source: &dyn CredentialSource,
    url: &str,
    intent: RemoteIntent,
) -> Result<SshTransport, Error> {
    let (user, _) = ssh_url_options(url);
    let request = CredentialRequest::for_remote_url(
        url,
        user,
        AllowedCredentialKinds {
            default_helper: false,
            username: true,
            ssh_agent: true,
            user_pass_plaintext: false,
        },
        intent,
    )?;
    source.ssh_transport(&request)
}

fn ssh_url_options(url: &str) -> (Option<&str>, Option<&str>) {
    if let Some(authority) =
        url.strip_prefix(SSH_SCHEME).and_then(|remainder| remainder.strip_prefix(SCHEME_SEPARATOR))
    {
        let authority = up_to(authority, PATH_SEPARATOR);
        let (user, host_port) = match authority.rsplit_once(USERINFO_SEPARATOR) {
            Some((user, host_port)) => (Some(user), host_port),
            None => (None, authority),
        };
        return (user, host_port.rsplit_once(PORT_SEPARATOR).map(|(_, port)| port));
    }
    (up_to(url, PORT_SEPARATOR).split_once(USERINFO_SEPARATOR).map(|(user, _)| user), None)
}

fn git(
    repo_path: &str,
    interactive: bool,
    policy: &SshTransport,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Command, Error> {
    let mut command = Command::new(GIT);
    command.arg(GIT_DIRECTORY_FLAG).arg(repo_path);
    for variable in REPOSITORY_ENVIRONMENT {
        command.env_remove(variable);
    }
    let repository = crate::repository::open_repository(repo_path)?;
    crate::git_environment::select_repository_location(&mut command, &repository, environment)?;
    if !interactive {
        command.env(GIT_TERMINAL_PROMPT, PROMPT_DISABLED);
    }
    if let SshTransport::Agent { socket } = policy {
        command.env(SSH_AGENT_VARIABLE, socket);
        command.env_remove(GIT_SSH);
        command.env(GIT_SSH_VARIANT, OPENSSH_VARIANT);
        command.env(GIT_SSH_COMMAND, SSH_BATCH_COMMAND);
    }
    Ok(command)
}

fn run(
    command: &mut Command,
    operation: &'static str,
    cancelled: &dyn Fn() -> bool,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
    interactive: bool,
    gate: Option<&HookGate>,
) -> Result<Output, Error> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if !interactive {
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    } else {
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => {
            Error::RemoteTransport { reason: TRANSPORT_PROGRAM_MISSING }
        }
        _ => transport_failed(),
    })?;
    let mut foreground = if interactive {
        match TerminalForeground::new(&mut child, ChildResume::AfterTerminalAccessStop, checkpoint)
        {
            Ok(foreground) => foreground,
            Err(error) => {
                terminate(&mut child)?;
                return Err(error);
            }
        }
    } else {
        None
    };
    let result = drive(&mut child, cancelled, checkpoint, interactive, &mut foreground, gate);
    let cleanup = if result.as_ref().is_ok_and(|output| output.status.success()) {
        child.wait().map(|_| ()).map_err(|_| transport_failed())
    } else {
        terminate(&mut child)
    };
    let restored = match foreground {
        Some(foreground) => foreground.restore(),
        None => Ok(()),
    };
    cleanup?;
    restored?;
    match result {
        Ok(output) if output.status.success() => Ok(output),
        Ok(output) => Err(classify_failure(operation, &output.stderr)),
        Err(error) => Err(error),
    }
}

fn transport_failed() -> Error {
    Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED }
}

fn classify_failure(operation: &'static str, stderr: &[u8]) -> Error {
    let lower = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    let local = lower
        .lines()
        .filter(|line| !line.trim_start().starts_with(REMOTE_STDERR_PREFIX))
        .collect::<Vec<_>>()
        .join("\n");
    let markers = [
        NON_FAST_FORWARD,
        FETCH_FIRST,
        PRE_RECEIVE_HOOK_DECLINED,
        REMOTE_REJECTED,
        AUTHENTICATION_DENIED,
        PUBLIC_KEY_DENIED,
        COULD_NOT_RESOLVE_HOST,
        NETWORK_UNREACHABLE,
        NO_ROUTE_TO_HOST,
        CONNECTION_REFUSED,
        CONNECTION_TIMED_OUT,
        HOST_KEY_VERIFICATION_FAILED,
        HOST_IDENTIFICATION_CHANGED,
        REPOSITORY_NOT_FOUND,
        NO_SUCH_REMOTE,
    ];
    let Some(detail) = markers.iter().find(|marker| local.contains(**marker)).copied() else {
        return match sanitized_detail(stderr) {
            Ok(detail) if detail.is_empty() => transport_failed(),
            Ok(detail) => Error::Git { operation, detail },
            Err(error) => error,
        };
    };
    Error::Git { operation, detail: detail.to_owned() }
}

fn is_invisible(character: char) -> bool {
    let code = u32::from(character);
    character.is_control()
        || FORMAT_CHARACTER_RANGES.iter().any(|(low, high)| (*low..=*high).contains(&code))
}

fn is_sensitive_word(word: &str) -> bool {
    let trimmed = word.trim_matches(&STDERR_TRIMMED[..]);
    let interior_label =
        trimmed.trim_end_matches(STDERR_LABEL_MARKER).contains(STDERR_LABEL_MARKER);
    let bare_host = !trimmed.contains(PATH_SEPARATOR) && trimmed.contains(STDERR_HOST_MARKER);
    let token = trimmed.len() >= STDERR_TOKEN_MIN_LEN
        && trimmed.chars().all(|c| c.is_alphanumeric() || STDERR_TOKEN_EXTRA.contains(&c));
    trimmed.contains(STDERR_URL_MARKER)
        || trimmed.contains(STDERR_ACCOUNT_MARKER)
        || interior_label
        || bare_host
        || token
}

fn sanitized_detail(stderr: &[u8]) -> Result<String, Error> {
    let home = current_user_home()?;
    let home = home.to_string_lossy();
    let text = String::from_utf8_lossy(stderr);
    let cause = text
        .lines()
        .map(|line| line.chars().filter(|c| !is_invisible(*c)).collect::<String>())
        .find(|line| {
            let lower = line.to_ascii_lowercase();
            line.chars().any(char::is_alphanumeric)
                && !lower.trim_start().starts_with(REMOTE_STDERR_PREFIX)
                && !STDERR_BOILERPLATE.iter().any(|boilerplate| lower.contains(boilerplate))
        })
        .map(|line| line.replace(&*home, STDERR_HOME_ALIAS));
    Ok(cause
        .iter()
        .flat_map(|line| line.split_whitespace())
        .map(|word| if is_sensitive_word(word) { STDERR_REDACTED } else { word })
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(STDERR_DETAIL_LIMIT)
        .collect())
}

fn classify_network_error(error: Error, url: &str) -> Error {
    let cause = match &error {
        Error::Git { detail, .. } => match detail.as_str() {
            AUTHENTICATION_DENIED | PUBLIC_KEY_DENIED => None,
            COULD_NOT_RESOLVE_HOST => Some(TransportCause::Dns),
            NETWORK_UNREACHABLE | NO_ROUTE_TO_HOST => Some(TransportCause::Unreachable),
            CONNECTION_REFUSED => Some(TransportCause::ConnectionRefused),
            CONNECTION_TIMED_OUT => Some(TransportCause::TimedOut),
            HOST_KEY_VERIFICATION_FAILED | HOST_IDENTIFICATION_CHANGED => {
                Some(TransportCause::HostKey)
            }
            REPOSITORY_NOT_FOUND => Some(TransportCause::RepositoryNotFound),
            _ => return error,
        },
        Error::RemoteTransport { reason } if *reason == SSH_TRANSPORT_FAILED => {
            Some(TransportCause::Protocol)
        }
        _ => return error,
    };
    let identity = match RemoteIdentity::parse(url) {
        Ok(identity) => identity,
        Err(validation) => return validation,
    };
    let host = identity.host().to_owned();
    let username = ssh_url_options(url).0.map(str::to_owned);
    match cause {
        Some(cause) => Error::Transport { host, username, cause },
        None => Error::Authentication { host, username },
    }
}

fn classify_push_error(
    error: Error,
    url: &str,
    remote_name: &str,
    branch_name: &str,
    branch_ref: &str,
    local_oid: Oid,
    advertised_oid: Option<Oid>,
) -> Error {
    let Error::Git { detail, .. } = &error else {
        return classify_network_error(error, url);
    };
    match detail.as_str() {
        NON_FAST_FORWARD | FETCH_FIRST => Error::PushNonFastForward {
            remote_name: remote_name.to_owned(),
            branch_name: branch_name.to_owned(),
            remote_oid: advertised_oid.map(|oid| oid.to_string()),
            local_oid: local_oid.to_string(),
        },
        PRE_RECEIVE_HOOK_DECLINED | REMOTE_REJECTED => Error::PushRejected {
            remote_name: remote_name.to_owned(),
            rejections: vec![PushRejection {
                ref_name: branch_ref.to_owned(),
                reason: detail.clone(),
            }],
        },
        _ => classify_network_error(error, url),
    }
}

fn child_pid(child: &Child) -> Result<Pid, Error> {
    i32::try_from(child.id()).ok().and_then(Pid::from_raw).ok_or_else(transport_failed)
}

struct TerminalForeground {
    terminal: File,
    original_group: libc::pid_t,
}

impl TerminalForeground {
    fn new(
        child: &mut Child,
        resume: ChildResume,
        checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
    ) -> Result<Option<Self>, Error> {
        let terminal = match File::open(CONTROLLING_TERMINAL) {
            Ok(terminal) => terminal,
            Err(error) if error.raw_os_error() == Some(libc::ENXIO) => return Ok(None),
            Err(_) => return Err(transport_failed()),
        };
        let original_group = unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) };
        if original_group == -1 {
            return Err(transport_failed());
        }
        if original_group != unsafe { libc::getpgrp() } {
            return Ok(None);
        }
        if let Some(checkpoint) = checkpoint {
            checkpoint()?;
        }
        let group = i32::try_from(child.id()).map_err(|_| transport_failed())?;
        let mut changed = false;
        let handed_off = child_pid(child).and_then(|pid| {
            handoff_process_group(pid, resume, || {
                set_terminal_group(&terminal, group)?;
                changed = true;
                Ok(())
            })
        });
        if let Err(error) = handed_off {
            if changed {
                set_terminal_group(&terminal, original_group)?;
                return Err(error);
            }
            if child.try_wait().map_err(|_| transport_failed())?.is_some() {
                return Ok(None);
            }
            return Err(error);
        }
        Ok(Some(Self { terminal, original_group }))
    }

    fn restore(&self) -> Result<(), Error> {
        set_terminal_group(&self.terminal, self.original_group)
    }

    fn suspend_child(&self, child: &Child, signal: i32) -> Result<(), Error> {
        suspend_until_foreground(&self.terminal)?;
        let group = i32::try_from(child.id()).map_err(|_| transport_failed())?;
        let resume = if signal == libc::SIGTTIN || signal == libc::SIGTTOU {
            ChildResume::ObservedStop(signal)
        } else {
            ChildResume::Always
        };
        handoff_process_group(child_pid(child)?, resume, || {
            set_terminal_group(&self.terminal, group)
        })
    }
}

fn suspend_until_foreground(terminal: &File) -> Result<(), Error> {
    loop {
        suspend_process_group()?;
        let group = unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) };
        if group == -1 {
            return Err(transport_failed());
        }
        if group == unsafe { libc::getpgrp() } {
            return Ok(());
        }
    }
}

fn suspend_process_group() -> Result<(), Error> {
    let mut blocked = unsafe { std::mem::zeroed::<libc::sigset_t>() };
    let mut previous = unsafe { std::mem::zeroed::<libc::sigset_t>() };
    if unsafe { libc::sigemptyset(&mut blocked) } == -1
        || unsafe { libc::sigaddset(&mut blocked, libc::SIGTSTP) } == -1
        || unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, &mut previous) } != 0
    {
        return Err(transport_failed());
    }
    let suspended = (|| {
        if unsafe { libc::pthread_kill(libc::pthread_self(), libc::SIGTSTP) } != 0
            || unsafe { libc::kill(0, libc::SIGTSTP) } == -1
            || unsafe { libc::pthread_sigmask(libc::SIG_UNBLOCK, &blocked, std::ptr::null_mut()) }
                != 0
        {
            return Err(transport_failed());
        }
        Ok(())
    })();
    if unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &previous, std::ptr::null_mut()) } != 0 {
        return Err(transport_failed());
    }
    suspended
}

fn suspend_background_job() -> Result<(), Error> {
    let terminal = File::open(CONTROLLING_TERMINAL).map_err(|_| transport_failed())?;
    suspend_until_foreground(&terminal)
}

fn set_terminal_group(terminal: &File, group: libc::pid_t) -> Result<(), Error> {
    let mut blocked = unsafe { std::mem::zeroed::<libc::sigset_t>() };
    let mut previous = unsafe { std::mem::zeroed::<libc::sigset_t>() };
    if unsafe { libc::sigemptyset(&mut blocked) } == -1
        || unsafe { libc::sigaddset(&mut blocked, libc::SIGTTOU) } == -1
        || unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, &mut previous) } != 0
    {
        return Err(transport_failed());
    }
    let changed = unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), group) };
    let unblocked =
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &previous, std::ptr::null_mut()) };
    if changed == -1 || unblocked != 0 {
        return Err(transport_failed());
    }
    Ok(())
}

fn terminate(child: &mut Child) -> Result<(), Error> {
    let pid = child_pid(child)?;
    match kill_process_group(pid, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH) => {}
        Err(_) => child.kill().map_err(|_| transport_failed())?,
    }
    child.wait().map_err(|_| transport_failed())?;
    Ok(())
}

fn drive(
    child: &mut Child,
    cancelled: &dyn Fn() -> bool,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
    interactive: bool,
    foreground: &mut Option<TerminalForeground>,
    gate: Option<&HookGate>,
) -> Result<Output, Error> {
    let mut stdout = child.stdout.take().ok_or_else(transport_failed)?;
    let mut stderr = child.stderr.take().ok_or_else(transport_failed)?;
    nonblocking(&stdout)?;
    nonblocking(&stderr)?;
    let idle_timeout = command_timeout()?;
    let mut last_progress = Instant::now();
    let mut waiting_for_hook = false;
    let mut out = Vec::new();
    let mut err = Vec::new();
    loop {
        let progress = drain(&mut stdout, &mut out, STDOUT_LIMIT, true)?
            + drain(&mut stderr, &mut err, STDERR_LIMIT, false)?;
        if progress != 0 {
            last_progress = Instant::now();
        }
        if let Some(status) = child.try_wait().map_err(|_| transport_failed())? {
            drain(&mut stdout, &mut out, STDOUT_LIMIT, true)?;
            drain(&mut stderr, &mut err, STDERR_LIMIT, false)?;
            return Ok(Output { status, stdout: out, stderr: err });
        }
        if let Some(signal) = child_stopped(child)? {
            if let Some(foreground) = foreground.as_ref() {
                let pid = child_pid(child)?;
                if resume_terminal_access_stop(pid, signal, || {
                    set_terminal_group(&foreground.terminal, pid.as_raw_nonzero().get())
                })? {
                    last_progress = Instant::now();
                    continue;
                }
                foreground.suspend_child(child, signal)?;
                last_progress = Instant::now();
                continue;
            }
            if interactive {
                suspend_background_job()?;
                *foreground =
                    TerminalForeground::new(child, ChildResume::ObservedStop(signal), None)?;
                if foreground.is_some() {
                    last_progress = Instant::now();
                    continue;
                }
            }
            return Err(Error::RemoteTransport { reason: SSH_COMMAND_STOPPED });
        }
        if let Some(foreground) = foreground.as_ref() {
            let pid = child_pid(child)?;
            if resume_late_terminal_stops(pid, || {
                set_terminal_group(&foreground.terminal, pid.as_raw_nonzero().get())
            })? {
                last_progress = Instant::now();
                continue;
            }
        }
        if cancelled() {
            return Err(Error::RemoteTransport { reason: SSH_COMMAND_CANCELLED });
        }
        if let Some(checkpoint) = checkpoint {
            checkpoint()?;
        }
        let was_waiting_for_hook = waiting_for_hook;
        waiting_for_hook = gate.is_some_and(HookGate::running_user_hook);
        if was_waiting_for_hook && !waiting_for_hook {
            last_progress = Instant::now();
        }
        if !interactive && !waiting_for_hook && last_progress.elapsed() >= idle_timeout {
            return Err(Error::RemoteTransport { reason: SSH_COMMAND_TIMEOUT });
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn nonblocking(pipe: &impl AsFd) -> Result<(), Error> {
    let flags = fcntl_getfl(pipe).map_err(|_| transport_failed())?;
    fcntl_setfl(pipe, flags | OFlags::NONBLOCK).map_err(|_| transport_failed())
}

fn command_timeout() -> Result<Duration, Error> {
    let configured = std::env::var_os(SERVER_TIMEOUT_ENV)
        .map(|value| {
            value
                .into_string()
                .map_err(|_| Error::Validation { reason: TIMEOUT_CONFIGURATION_INVALID.to_owned() })
        })
        .transpose()?;
    let milliseconds =
        NetworkTimeouts::from_overrides(None, configured.as_deref())?.server_milliseconds;
    let milliseconds = u64::try_from(milliseconds)
        .map_err(|_| Error::Validation { reason: TIMEOUT_CONFIGURATION_INVALID.to_owned() })?;
    Ok(Duration::from_millis(milliseconds))
}

fn drain(
    reader: &mut impl Read,
    collected: &mut Vec<u8>,
    limit: usize,
    enforce_limit: bool,
) -> Result<usize, Error> {
    let mut chunk = [0; READ_CHUNK];
    let mut progress = 0;
    for _ in 0..READS_PER_POLL {
        match reader.read(&mut chunk) {
            Ok(0) => return Ok(progress),
            Ok(count) => {
                progress += count;
                if enforce_limit && collected.len().saturating_add(count) > limit {
                    return Err(Error::RemoteTransport { reason: SSH_OUTPUT_LIMIT });
                }
                let retained = count.min(limit.saturating_sub(collected.len()));
                collected.extend_from_slice(&chunk[..retained]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(progress),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(transport_failed()),
        }
    }
    Ok(progress)
}

fn advertised(
    repo: &Repository,
    target: TransportTarget<'_>,
    remote_name: &str,
    advertised_ref: AdvertisedRef<'_>,
    interactive: bool,
    policy: &SshTransport,
) -> Result<Option<Oid>, Error> {
    let TransportTarget { repo_path, url, environment } = target;
    let AdvertisedRef { name: branch_ref, is_tag } = advertised_ref;
    let mut command = git(repo_path, interactive, policy, environment)?;
    command.arg(LS_REMOTE).arg(if is_tag { TAGS_FLAG } else { HEADS_FLAG });
    let config = repo.config().map_err(|_| transport_failed())?;
    let upload_pack_key = format!("{REMOTE_CONFIG_PREFIX}{remote_name}{UPLOAD_PACK_CONFIG_SUFFIX}");
    match config.get_string(&upload_pack_key) {
        Ok(upload_pack) => {
            command.arg(format!("{UPLOAD_PACK_FLAG}{upload_pack}"));
        }
        Err(error) if error.code() == git2::ErrorCode::NotFound => {}
        Err(_) => return Err(transport_failed()),
    }
    command.arg(ARGUMENT_END).arg(url).arg(branch_ref);
    let output = run(&mut command, LS_REMOTE, &|| false, None, interactive, None)
        .map_err(|error| classify_network_error(error, url))?;
    if output.stdout.len() as u64 > MAX_ADVERTISEMENT_BYTES {
        return Err(Error::RemoteTransport { reason: SSH_OUTPUT_LIMIT });
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| Error::RemoteTransport { reason: SSH_ADVERTISEMENT_INVALID })?;
    let mut advertised = None;
    for line in text.lines() {
        let (oid, name) = line
            .split_once(ADVERTISEMENT_SEPARATOR)
            .ok_or(Error::RemoteTransport { reason: SSH_ADVERTISEMENT_INVALID })?;
        if name != branch_ref || advertised.is_some() {
            return Err(Error::RemoteTransport { reason: SSH_ADVERTISEMENT_INVALID });
        }
        advertised = Some(
            Oid::from_str(oid)
                .map_err(|_| Error::RemoteTransport { reason: SSH_ADVERTISEMENT_INVALID })?,
        );
    }
    Ok(advertised)
}

fn references(repo: &Repository) -> Result<BTreeMap<String, Oid>, Error> {
    let mut result = BTreeMap::new();
    for reference in
        repo.references().map_err(|_| Error::RemoteTransport { reason: SSH_REF_SNAPSHOT_FAILED })?
    {
        let reference =
            reference.map_err(|_| Error::RemoteTransport { reason: SSH_REF_SNAPSHOT_FAILED })?;
        let name = reference
            .name()
            .map_err(|_| Error::RemoteTransport { reason: SSH_REF_SNAPSHOT_FAILED })?;
        if let Some(oid) = reference.target() {
            result.insert(name.to_owned(), oid);
        }
    }
    Ok(result)
}

fn prepare(repo: &Repository, url: &str) -> Result<(), Error> {
    let config =
        repo.config().map_err(|_| Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })?;
    let core_command = match config.get_string(CORE_SSH_COMMAND) {
        Ok(command) => Some(command),
        Err(error) if error.code() == git2::ErrorCode::NotFound => None,
        Err(_) => return Err(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE }),
    };
    if std::env::var_os(GIT_SSH_COMMAND).is_some()
        || std::env::var_os(GIT_SSH).is_some()
        || core_command.is_some()
    {
        return Ok(());
    }
    let identity = RemoteIdentity::parse(url)?;
    let (user, port) = ssh_url_options(url);
    let configured = ssh_config(identity.host(), user, port, None)?;
    let defaults = ssh_config(identity.host(), user, port, Some(Path::new(SSH_EMPTY_CONFIG)))?;
    if configured.identities == defaults.identities {
        return Ok(());
    }
    let custom: Vec<_> =
        configured.identities.iter().filter(|path| !defaults.identities.contains(path)).collect();
    let selected = if custom.is_empty() { configured.identities.iter().collect() } else { custom };
    let repository_directory = repository_directory(repo)?;
    for path in selected {
        let Some(path) = expand_identity(path, &configured, identity.host(), repository_directory)?
        else {
            return Ok(());
        };
        if identity_usable(&path)? {
            return Ok(());
        }
    }
    if agent_available() {
        return Ok(());
    }
    Err(Error::RemoteTransport { reason: SSH_IDENTITY_UNAVAILABLE })
}

fn identity_usable(path: &Path) -> Result<bool, Error> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if identity_skipped(&error) => return Ok(false),
        Err(_) => return Err(Error::RemoteTransport { reason: SSH_IDENTITY_UNAVAILABLE }),
    };
    if !metadata.is_file() {
        return Ok(false);
    }
    match File::open(path) {
        Ok(_) => Ok(true),
        Err(error) if identity_skipped(&error) => Ok(false),
        Err(_) => Err(Error::RemoteTransport { reason: SSH_IDENTITY_UNAVAILABLE }),
    }
}

fn identity_skipped(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied)
        || error.raw_os_error() == Some(libc::ENOTDIR)
}

fn agent_available() -> bool {
    std::env::var_os(SSH_AGENT_VARIABLE).is_some_and(|socket| !socket.is_empty())
}

pub fn ssh_login_user(request: &CredentialRequest) -> Result<String, Error> {
    if let Some(user) = request.username_from_url() {
        return Ok(user.to_owned());
    }
    let (_, port) = ssh_url_options(request.url());
    match ssh_config(request.remote().host(), None, port, None) {
        Ok(config) => Ok(config.user),
        Err(Error::RemoteTransport { reason: TRANSPORT_PROGRAM_MISSING }) => current_account_name(),
        Err(error) => Err(error),
    }
}

struct SshConfig {
    identities: Vec<String>,
    hostname: String,
    user: String,
    port: String,
}

fn ssh_config(
    host: &str,
    user: Option<&str>,
    port: Option<&str>,
    config: Option<&Path>,
) -> Result<SshConfig, Error> {
    let mut command = Command::new(SSH);
    if let Some(path) = config {
        command.arg(SSH_CONFIG_FILE_FLAG).arg(path);
    }
    if let Some(user) = user {
        command.arg(SSH_CONFIG_USER_FLAG).arg(user);
    }
    if let Some(port) = port {
        command.arg(SSH_CONFIG_PORT_FLAG).arg(port);
    }
    command.arg(SSH_CONFIG_QUERY).arg(host);
    let output = run(&mut command, SSH, &|| false, None, false, None)?;
    if output.stdout.len() as u64 > MAX_SSH_CONFIG_BYTES {
        return Err(Error::RemoteTransport { reason: SSH_OUTPUT_LIMIT });
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })?;
    let identities = text
        .lines()
        .filter_map(|line| line.strip_prefix(SSH_IDENTITY_KEY))
        .filter(|path| *path != IDENTITY_NONE)
        .map(str::to_owned)
        .collect();
    let value = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key))
            .map(str::to_owned)
            .ok_or(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })
    };
    Ok(SshConfig {
        identities,
        hostname: value(SSH_HOSTNAME_KEY)?,
        user: value(SSH_USER_KEY)?,
        port: value(SSH_PORT_KEY)?,
    })
}

fn expand_identity(
    path: &str,
    config: &SshConfig,
    original_host: &str,
    repository_directory: &Path,
) -> Result<Option<PathBuf>, Error> {
    if path.contains(SSH_IDENTITY_EXPANSION_PREFIX) {
        return Ok(None);
    }
    let home = current_user_home()?;
    let mut expanded = String::new();
    let mut chars = path.chars();
    while let Some(character) = chars.next() {
        if character != SSH_TOKEN_MARKER {
            expanded.push(character);
            continue;
        }
        let token =
            chars.next().ok_or(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })?;
        match token {
            SSH_TOKEN_MARKER => expanded.push(SSH_TOKEN_MARKER),
            SSH_TOKEN_HOST => expanded.push_str(&config.hostname),
            SSH_TOKEN_ORIGINAL_HOST => expanded.push_str(original_host),
            SSH_TOKEN_REMOTE_USER => expanded.push_str(&config.user),
            SSH_TOKEN_PORT => expanded.push_str(&config.port),
            SSH_TOKEN_HOME => expanded.push_str(&home.to_string_lossy()),
            _ => return Ok(None),
        }
    }
    if let Some(rest) = expanded.strip_prefix(SSH_HOME_PREFIX) {
        return Ok(Some(home.join(rest)));
    }
    if let Some((user, rest)) = expanded
        .strip_prefix(SSH_USER_HOME_PREFIX)
        .and_then(|value| value.split_once(PATH_SEPARATOR))
    {
        return Ok(Some(user_home(user)?.join(rest)));
    }
    let expanded = PathBuf::from(expanded);
    if expanded.is_absolute() {
        return Ok(Some(expanded));
    }
    Ok(Some(repository_directory.join(expanded)))
}

fn current_user_home() -> Result<PathBuf, Error> {
    current_account(account_home)
}

fn current_account_name() -> Result<String, Error> {
    current_account(account_name)
}

fn current_account<T>(
    read: impl FnOnce(libc::c_int, *mut libc::passwd) -> Result<T, Error>,
) -> Result<T, Error> {
    let uid = unsafe { libc::getuid() };
    let mut account = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buffer = vec![0_u8; PASSWD_BUFFER_BYTES];
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            account.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    read(status, result)
}

fn user_home(user: &str) -> Result<PathBuf, Error> {
    let name = CString::new(user)
        .map_err(|_| Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })?;
    let mut account = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buffer = vec![0_u8; PASSWD_BUFFER_BYTES];
    let status = unsafe {
        libc::getpwnam_r(
            name.as_ptr(),
            account.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    account_home(status, result)
}

fn account_home(status: libc::c_int, account: *mut libc::passwd) -> Result<PathBuf, Error> {
    if status != 0 || account.is_null() {
        return Err(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE });
    }
    let directory_pointer = unsafe { (*account).pw_dir };
    if directory_pointer.is_null() {
        return Err(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE });
    }
    let directory = unsafe { CStr::from_ptr(directory_pointer) };
    Ok(PathBuf::from(OsStr::from_bytes(directory.to_bytes())))
}

fn account_name(status: libc::c_int, account: *mut libc::passwd) -> Result<String, Error> {
    let unavailable = || Error::RemoteTransport { reason: SSH_LOCAL_USER_UNAVAILABLE };
    if status != 0 || account.is_null() {
        return Err(unavailable());
    }
    let name_pointer = unsafe { (*account).pw_name };
    if name_pointer.is_null() {
        return Err(unavailable());
    }
    let name = unsafe { CStr::from_ptr(name_pointer) }.to_str().map_err(|_| unavailable())?;
    if name.is_empty() {
        return Err(unavailable());
    }
    Ok(name.to_owned())
}
