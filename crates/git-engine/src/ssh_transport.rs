use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::io::Read;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use git2::{Oid, Repository};
use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
use rustix::io::Errno;
use rustix::process::{kill_process_group, Pid, Signal};
use shared_errors::{Error, PushRejection};

use super::{
    classify_remote_url, is_fast_forward, push_url, RemoteEndpoint, TransportCheckpointPhase,
};
use crate::credentials::{RemoteIdentity, RemoteScheme};
use crate::network_timeouts::{NetworkTimeouts, SERVER_TIMEOUT_ENV};
use shared_types::{DeleteRemoteBranchOutcome, FetchOutcome, FetchRequest, PushOutcome, RefUpdate};

const GIT: &str = "git";
const SSH: &str = "ssh";
const FETCH: &str = "fetch";
const PUSH: &str = "push";
const LS_REMOTE: &str = "ls-remote";
const SSH_CONFIG_QUERY: &str = "-G";
const SSH_CONFIG_FILE_FLAG: &str = "-F";
const SSH_CONFIG_USER_FLAG: &str = "-l";
const SSH_CONFIG_PORT_FLAG: &str = "-p";
const SSH_EMPTY_CONFIG: &str = "/dev/null";
const GIT_SSH_COMMAND: &str = "GIT_SSH_COMMAND";
const GIT_SSH: &str = "GIT_SSH";
const CORE_SSH_COMMAND: &str = "core.sshCommand";
const HOME: &str = "HOME";
const GIT_DIRECTORY_FLAG: &str = "-C";
const GIT_TERMINAL_PROMPT: &str = "GIT_TERMINAL_PROMPT";
const PROMPT_DISABLED: &str = "0";
const CONTROLLING_TERMINAL: &str = "/dev/tty";
const ARGUMENT_END: &str = "--";
const HEADS_FLAG: &str = "--heads";
const FORCE_FLAG: &str = "--force";
const FORCE_WITH_LEASE_FLAG: &str = "--force-with-lease=";
const CONFIG_FLAG: &str = "-c";
const HOOKS_PATH_CONFIG: &str = "core.hooksPath";
const PRE_PUSH_HOOK: &str = "pre-push";
const DEFAULT_HOOKS_DIRECTORY: &str = "hooks";
const HOOK_READY_ENV: &str = "GITVANE_HOOK_READY";
const HOOK_ALLOW_ENV: &str = "GITVANE_HOOK_ALLOW";
const HOOK_DENY_ENV: &str = "GITVANE_HOOK_DENY";
const USER_HOOK_ENV: &str = "GITVANE_USER_PRE_PUSH";
const HOOK_READY_FILE: &str = "ready";
const HOOK_ALLOW_FILE: &str = "allow";
const HOOK_DENY_FILE: &str = "deny";
const HOOK_EXECUTABLE_MODE: u32 = 0o700;
const HOOK_EXECUTABLE_BITS: u32 = 0o111;
const HOOK_SCRIPT: &str = "#!/bin/sh\n: > \"$GITVANE_HOOK_READY\"\nwhile [ ! -e \"$GITVANE_HOOK_ALLOW\" ]; do\n  if [ -e \"$GITVANE_HOOK_DENY\" ]; then exit 1; fi\n  sleep 0.02\ndone\nif [ -n \"$GITVANE_USER_PRE_PUSH\" ]; then exec \"$GITVANE_USER_PRE_PUSH\" \"$@\"; fi\nexit 0\n";
const NO_PRUNE_FLAG: &str = "--no-prune";
const NO_TAGS_FLAG: &str = "--no-tags";
const EMPTY_REFMAP_FLAG: &str = "--refmap=";
const NO_FETCH_HEAD_FLAG: &str = "--no-write-fetch-head";
const IDENTITY_NONE: &str = "none";
const REPOSITORY_ENVIRONMENT: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
];
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const STDERR_LIMIT: usize = 8192;
const STDOUT_LIMIT: usize = 65536;
const READ_CHUNK: usize = 4096;
const READS_PER_POLL: usize = 8;
const STAGING_PREFIX: &str = "refs/gitvane/staging";
const STAGING_VALUE: &str = "value";
const TAG_REF_PREFIX: &str = "refs/tags/";
const TAG_GLOB: &str = "refs/tags/*";
const GLOB: char = '*';
const REFSPEC_SEPARATOR: char = ':';
const FORCE_PREFIX: char = '+';
const STAGING_FAILED: &str = "SSH fetch staging failed";
const TIMEOUT_CONFIGURATION_INVALID: &str = "SSH command timeout is invalid";
const PASSWD_BUFFER_BYTES: usize = 16384;
const SSH_IDENTITY_UNAVAILABLE: &str = "configured SSH identity is missing or unreadable";
const SSH_CONFIG_UNAVAILABLE: &str = "SSH configuration could not be resolved";
const SSH_TRANSPORT_FAILED: &str = "SSH transport command failed";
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
const CONNECTION_REFUSED: &str = "connection refused";
const CONNECTION_TIMED_OUT: &str = "connection timed out";
const PRE_RECEIVE_HOOK_DECLINED: &str = "pre-receive hook declined";
const REMOTE_REJECTED: &str = "remote rejected";
const SSH_IDENTITY_KEY: &str = "identityfile ";
const MAX_SSH_CONFIG_BYTES: u64 = 64 * 1024;
const MAX_ADVERTISEMENT_BYTES: u64 = 4096;

pub(super) fn is_ssh(url: &str) -> Result<bool, Error> {
    Ok(
        matches!(classify_remote_url(url)?, RemoteEndpoint::Network(identity) if identity.scheme() == RemoteScheme::Ssh),
    )
}

pub(super) fn fetch(
    repo: &Repository,
    repo_path: &str,
    refspecs: &[String],
    request: &FetchRequest,
    cancelled: &dyn Fn() -> bool,
    checkpoint: Option<&dyn Fn(TransportCheckpointPhase) -> Result<(), Error>>,
    interactive: bool,
) -> Result<(FetchOutcome, bool), Error> {
    let remote_name = &request.remote_name;
    let outcome = || FetchOutcome { remote_name: remote_name.to_owned(), updates: Vec::new() };
    if cancelled() {
        return Ok((outcome(), false));
    }
    let remote = repo.find_remote(remote_name).map_err(|error| super::git_err(FETCH, error))?;
    let url = super::fetch_url(&remote)?;
    prepare(repo, url)?;
    let before = references(repo)?;
    let mut nonce = [0_u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| Error::RemoteTransport { reason: STAGING_FAILED })?;
    let stage = format!("{STAGING_PREFIX}/{:032x}", u128::from_ne_bytes(nonce));
    if !staged_references(repo, &stage)?.is_empty() {
        return Err(Error::RemoteTransport { reason: STAGING_FAILED });
    }
    let mappings = staged_refspecs(&stage, refspecs)?;
    let mut command = git(repo_path, interactive);
    command
        .arg(FETCH)
        .arg(NO_PRUNE_FLAG)
        .arg(NO_TAGS_FLAG)
        .arg(NO_FETCH_HEAD_FLAG)
        .arg(EMPTY_REFMAP_FLAG);
    command.arg(ARGUMENT_END).arg(remote_name);
    command.args(mappings.iter().map(|mapping| &mapping.fetch_refspec));
    if request.download_tags {
        command.arg(format!("+{TAG_GLOB}:{stage}/tags/*"));
    }
    let progress = || {
        if let Some(checkpoint) = checkpoint {
            checkpoint(TransportCheckpointPhase::BeforeDispatch)?;
        }
        Ok(())
    };
    let transfer = run(&mut command, FETCH, cancelled, Some(&progress), interactive)
        .map_err(|error| classify_network_error(error, url));
    if let Err(error) = transfer {
        remove_staging(repo, &stage)?;
        if cancelled() {
            return Ok((outcome(), false));
        }
        return Err(error);
    }
    if cancelled() {
        remove_staging(repo, &stage)?;
        return Ok((outcome(), false));
    }
    let publication = (|| {
        if let Some(checkpoint) = checkpoint {
            checkpoint(TransportCheckpointPhase::FetchBeforeTipUpdate)?;
            checkpoint(TransportCheckpointPhase::FetchBeforeTipUpdate)?;
        }
        publish_staging(repo, &stage, &mappings, request.prune, request.download_tags)
    })();
    remove_staging(repo, &stage)?;
    publication?;
    let after = references(repo)?;
    let mut updates: Vec<RefUpdate> = after
        .iter()
        .filter_map(|(ref_name, new_oid)| {
            let old_oid = before.get(ref_name).copied().map_or(Oid::zero(), std::convert::identity);
            (old_oid != *new_oid).then(|| RefUpdate {
                ref_name: ref_name.clone(),
                old_oid: old_oid.to_string(),
                new_oid: new_oid.to_string(),
            })
        })
        .collect();
    for (ref_name, old_oid) in before {
        if !after.contains_key(&ref_name) {
            updates.push(RefUpdate {
                ref_name,
                old_oid: old_oid.to_string(),
                new_oid: Oid::zero().to_string(),
            });
        }
    }
    Ok((FetchOutcome { remote_name: remote_name.to_owned(), updates }, true))
}

struct StagedMapping {
    prefix: String,
    destination: String,
    fetch_refspec: String,
    forced: bool,
    wildcard: bool,
}

fn staged_refspecs(stage: &str, refspecs: &[String]) -> Result<Vec<StagedMapping>, Error> {
    refspecs
        .iter()
        .enumerate()
        .map(|(index, refspec)| {
            let (forced, body) = match refspec.strip_prefix(FORCE_PREFIX) {
                Some(body) => (true, body),
                None => (false, refspec.as_str()),
            };
            let (source, destination) = body
                .split_once(REFSPEC_SEPARATOR)
                .ok_or_else(|| Error::RemoteTransport { reason: STAGING_FAILED })?;
            let wildcard = source.ends_with(GLOB);
            let prefix = format!("{stage}/{index}/");
            let staged =
                if wildcard { format!("{prefix}*") } else { format!("{prefix}{STAGING_VALUE}") };
            Ok(StagedMapping {
                prefix,
                destination: destination.to_owned(),
                fetch_refspec: format!("+{source}:{staged}"),
                forced,
                wildcard,
            })
        })
        .collect()
}

fn staged_references(repo: &Repository, stage: &str) -> Result<BTreeMap<String, Oid>, Error> {
    let all = references(repo)?;
    let prefix = format!("{stage}/");
    Ok(all.into_iter().filter(|(name, _)| name.starts_with(&prefix)).collect())
}

fn remove_staging(repo: &Repository, stage: &str) -> Result<(), Error> {
    for (name, _) in staged_references(repo, stage)? {
        let mut reference = repo.find_reference(&name).map_err(|_| transport_failed())?;
        reference.delete().map_err(|_| transport_failed())?;
    }
    Ok(())
}

fn publish_staging(
    repo: &Repository,
    stage: &str,
    mappings: &[StagedMapping],
    prune: bool,
    download_tags: bool,
) -> Result<(), Error> {
    let staged = staged_references(repo, stage)?;
    let before = references(repo)?;
    let mut desired = BTreeMap::new();
    let mut prune_prefixes = Vec::new();
    let mut prune_exact = Vec::new();
    for mapping in mappings {
        let destination_prefix = mapping.destination.trim_end_matches(GLOB);
        if mapping.wildcard && prune {
            prune_prefixes.push(destination_prefix.to_owned());
        } else if prune && !staged.contains_key(&format!("{}{STAGING_VALUE}", mapping.prefix)) {
            prune_exact.push(mapping.destination.clone());
        }
        for (name, oid) in &staged {
            let Some(suffix) = name.strip_prefix(&mapping.prefix) else { continue };
            if !mapping.wildcard && suffix != STAGING_VALUE {
                continue;
            }
            let target = if mapping.wildcard {
                format!("{destination_prefix}{suffix}")
            } else {
                mapping.destination.clone()
            };
            if let Some(old_oid) = before.get(&target) {
                if *old_oid != *oid && !mapping.forced && !is_fast_forward(repo, *oid, *old_oid)? {
                    return Err(Error::RemoteTransport { reason: STAGING_FAILED });
                }
            }
            desired.insert(target, *oid);
        }
    }
    if download_tags {
        let tag_prefix = format!("{stage}/tags/");
        for (name, oid) in &staged {
            if let Some(suffix) = name.strip_prefix(&tag_prefix) {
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

struct HookGate {
    directory: tempfile::TempDir,
    completed: Cell<bool>,
}

impl HookGate {
    fn new(repo: &Repository) -> Result<Self, Error> {
        let directory = tempfile::tempdir().map_err(|_| hook_gate_failed())?;
        let hook = directory.path().join(PRE_PUSH_HOOK);
        std::fs::write(&hook, HOOK_SCRIPT).map_err(|_| hook_gate_failed())?;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(HOOK_EXECUTABLE_MODE))
            .map_err(|_| hook_gate_failed())?;
        let gate = Self { directory, completed: Cell::new(false) };
        Ok(gate)
    }

    fn configure(&self, repo: &Repository, command: &mut Command) -> Result<(), Error> {
        let user_hook = user_pre_push_hook(repo)?;
        let mut hooks_path = OsString::from(HOOKS_PATH_CONFIG);
        hooks_path.push("=");
        hooks_path.push(self.directory.path().as_os_str());
        command.arg(CONFIG_FLAG).arg(hooks_path);
        command.env(HOOK_READY_ENV, self.directory.path().join(HOOK_READY_FILE));
        command.env(HOOK_ALLOW_ENV, self.directory.path().join(HOOK_ALLOW_FILE));
        command.env(HOOK_DENY_ENV, self.directory.path().join(HOOK_DENY_FILE));
        if let Some(user_hook) = user_hook {
            command.env(USER_HOOK_ENV, user_hook);
        } else {
            command.env_remove(USER_HOOK_ENV);
        }
        Ok(())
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
}

fn hook_gate_failed() -> Error {
    Error::RemoteTransport { reason: SSH_HOOK_GATE_FAILED }
}

fn repository_directory(repo: &Repository) -> Result<&Path, Error> {
    if repo.is_bare() {
        return Ok(repo.path());
    }
    repo.workdir().ok_or_else(transport_failed)
}

fn user_pre_push_hook(repo: &Repository) -> Result<Option<PathBuf>, Error> {
    let config = repo.config().map_err(|_| hook_gate_failed())?;
    let hooks = match config.get_path(HOOKS_PATH_CONFIG) {
        Ok(path) => path,
        Err(error) if error.code() == git2::ErrorCode::NotFound => {
            repo.path().join(DEFAULT_HOOKS_DIRECTORY)
        }
        Err(_) => return Err(hook_gate_failed()),
    };
    let hooks = if hooks.is_absolute() { hooks } else { repository_directory(repo)?.join(hooks) };
    let hook = hooks.join(PRE_PUSH_HOOK);
    match std::fs::metadata(&hook) {
        Ok(metadata)
            if metadata.is_file() && metadata.permissions().mode() & HOOK_EXECUTABLE_BITS != 0 =>
        {
            Ok(Some(hook))
        }
        Ok(_) => Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(hook_gate_failed()),
    }
}

fn run_push(
    gate: &HookGate,
    command: &mut Command,
    interactive: bool,
    expect_hook: bool,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
) -> Result<(), Error> {
    let fence = || gate.poll(checkpoint);
    let result = run(command, PUSH, &|| false, Some(&fence), interactive);
    if result.is_err() {
        gate.deny()?;
    }
    result?;
    if expect_hook && !gate.completed.get() {
        return Err(hook_gate_failed());
    }
    Ok(())
}

pub(super) fn push(
    repo: &Repository,
    repo_path: &str,
    remote_name: &str,
    local_oid: Oid,
    request: &shared_types::PushRequest,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    interactive: bool,
) -> Result<PushOutcome, Error> {
    let branch_name = &request.branch_name;
    let branch_ref = format!("{}{branch_name}", super::LOCAL_BRANCH_PREFIX);
    let remote = repo.find_remote(remote_name).map_err(|error| super::git_err(PUSH, error))?;
    let url = push_url(&remote)?;
    prepare(repo, url)?;
    let advertised_oid = advertised(repo_path, remote_name, &branch_ref, url, interactive)?;
    if let Some(remote_oid) = advertised_oid {
        if !request.force && !is_fast_forward(repo, local_oid, remote_oid)? {
            return Err(Error::PushNonFastForward {
                remote_name: remote_name.to_owned(),
                branch_name: branch_name.to_owned(),
                remote_oid: Some(remote_oid.to_string()),
                local_oid: local_oid.to_string(),
            });
        }
    }
    let mut command = git(repo_path, interactive);
    let gate = HookGate::new(repo)?;
    gate.configure(repo, &mut command)?;
    command.arg(PUSH);
    if request.force {
        command.arg(FORCE_FLAG);
    }
    command.arg(ARGUMENT_END).arg(remote_name).arg(format!("{branch_ref}:{branch_ref}"));
    run_push(&gate, &mut command, interactive, advertised_oid != Some(local_oid), checkpoint)
        .map_err(|error| {
            classify_push_error(
                error,
                url,
                remote_name,
                branch_name,
                &branch_ref,
                local_oid,
                advertised_oid,
            )
        })?;
    Ok(PushOutcome {
        remote_name: remote_name.to_owned(),
        branch_name: branch_name.to_owned(),
        local_oid: local_oid.to_string(),
        advertised_remote_oid: advertised_oid.map(|oid| oid.to_string()),
    })
}

pub(super) fn delete(
    repo: &Repository,
    repo_path: &str,
    remote_name: &str,
    branch_ref: &str,
    expected_oid: Oid,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    interactive: bool,
) -> Result<DeleteRemoteBranchOutcome, Error> {
    let branch_name = branch_ref
        .strip_prefix(super::LOCAL_BRANCH_PREFIX)
        .ok_or(Error::RemoteTransport { reason: STAGING_FAILED })?;
    let remote = repo.find_remote(remote_name).map_err(|error| super::git_err(PUSH, error))?;
    let url = push_url(&remote)?;
    prepare(repo, url)?;
    let observed = advertised(repo_path, remote_name, branch_ref, url, interactive)?;
    if observed != Some(expected_oid) {
        return Err(Error::RemoteBranchDeleteRefused {
            remote_name: remote_name.to_owned(),
            branch_name: branch_name.to_owned(),
            expected_remote_oid: expected_oid.to_string(),
            advertised_remote_oid: observed.map(|oid| oid.to_string()),
        });
    }
    let mut command = git(repo_path, interactive);
    let gate = HookGate::new(repo)?;
    gate.configure(repo, &mut command)?;
    command
        .arg(PUSH)
        .arg(format!("{FORCE_WITH_LEASE_FLAG}{branch_ref}:{expected_oid}"))
        .arg(ARGUMENT_END)
        .arg(remote_name)
        .arg(format!(":{branch_ref}"));
    run_push(&gate, &mut command, interactive, true, checkpoint).map_err(|error| {
        classify_push_error(
            error,
            url,
            remote_name,
            branch_name,
            branch_ref,
            expected_oid,
            observed,
        )
    })?;
    Ok(DeleteRemoteBranchOutcome {
        remote_name: remote_name.to_owned(),
        branch_name: branch_name.to_owned(),
        deleted_remote_oid: expected_oid.to_string(),
    })
}

fn git(repo_path: &str, interactive: bool) -> Command {
    let mut command = Command::new(GIT);
    command.arg(GIT_DIRECTORY_FLAG).arg(repo_path);
    for variable in REPOSITORY_ENVIRONMENT {
        command.env_remove(variable);
    }
    if !interactive {
        command.env(GIT_TERMINAL_PROMPT, PROMPT_DISABLED);
    }
    command
}

fn run(
    command: &mut Command,
    operation: &'static str,
    cancelled: &dyn Fn() -> bool,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
    interactive: bool,
) -> Result<Output, Error> {
    let grouped = !interactive || std::fs::File::open(CONTROLLING_TERMINAL).is_err();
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
    } else if grouped {
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|_| transport_failed())?;
    let result = drive(&mut child, cancelled, checkpoint);
    let cleanup = terminate(&mut child, grouped);
    match (result, cleanup) {
        (Ok(output), Ok(())) if output.status.success() => Ok(output),
        (Ok(output), Ok(())) => Err(classify_failure(operation, &output.stderr)),
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
    }
}

fn transport_failed() -> Error {
    Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED }
}

fn classify_failure(operation: &'static str, stderr: &[u8]) -> Error {
    let lower = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    let markers = [
        NON_FAST_FORWARD,
        FETCH_FIRST,
        PRE_RECEIVE_HOOK_DECLINED,
        REMOTE_REJECTED,
        AUTHENTICATION_DENIED,
        PUBLIC_KEY_DENIED,
        COULD_NOT_RESOLVE_HOST,
        CONNECTION_REFUSED,
        CONNECTION_TIMED_OUT,
    ];
    let Some(detail) = markers.iter().find(|marker| lower.contains(**marker)).copied() else {
        return transport_failed();
    };
    Error::Git { operation, detail: detail.to_owned() }
}

fn classify_network_error(error: Error, url: &str) -> Error {
    let Error::Git { detail, .. } = &error else { return error };
    let identity = match RemoteIdentity::parse(url) {
        Ok(identity) => identity,
        Err(_) => return error,
    };
    let host = identity.host().to_owned();
    let username = url_user(url).map(str::to_owned);
    match detail.as_str() {
        AUTHENTICATION_DENIED | PUBLIC_KEY_DENIED => Error::Authentication { host, username },
        COULD_NOT_RESOLVE_HOST | CONNECTION_REFUSED | CONNECTION_TIMED_OUT => {
            Error::Transport { host, username }
        }
        _ => error,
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

fn terminate(child: &mut Child, grouped: bool) -> Result<(), Error> {
    let pid = child_pid(child)?;
    if grouped {
        match kill_process_group(pid, Signal::KILL) {
            Ok(()) | Err(Errno::SRCH) => {}
            Err(_) => child.kill().map_err(|_| transport_failed())?,
        }
    } else if child.try_wait().map_err(|_| transport_failed())?.is_none() {
        child.kill().map_err(|_| transport_failed())?;
    }
    child.wait().map_err(|_| transport_failed())?;
    Ok(())
}

fn drive(
    child: &mut Child,
    cancelled: &dyn Fn() -> bool,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
) -> Result<Output, Error> {
    let mut stdout = child.stdout.take().ok_or_else(transport_failed)?;
    let mut stderr = child.stderr.take().ok_or_else(transport_failed)?;
    nonblocking(&stdout)?;
    nonblocking(&stderr)?;
    let deadline = Instant::now() + command_timeout()?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    loop {
        if cancelled() {
            return Err(Error::RemoteTransport { reason: SSH_COMMAND_CANCELLED });
        }
        if Instant::now() >= deadline {
            return Err(Error::RemoteTransport { reason: SSH_COMMAND_TIMEOUT });
        }
        if let Some(checkpoint) = checkpoint {
            checkpoint()?;
        }
        drain(&mut stdout, &mut out, STDOUT_LIMIT, true)?;
        drain(&mut stderr, &mut err, STDERR_LIMIT, false)?;
        if let Some(status) = child.try_wait().map_err(|_| transport_failed())? {
            drain(&mut stdout, &mut out, STDOUT_LIMIT, true)?;
            drain(&mut stderr, &mut err, STDERR_LIMIT, false)?;
            return Ok(Output { status, stdout: out, stderr: err });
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
) -> Result<(), Error> {
    let mut chunk = [0; READ_CHUNK];
    for _ in 0..READS_PER_POLL {
        match reader.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                if enforce_limit && collected.len().saturating_add(count) > limit {
                    return Err(Error::RemoteTransport { reason: SSH_OUTPUT_LIMIT });
                }
                let retained = count.min(limit.saturating_sub(collected.len()));
                collected.extend_from_slice(&chunk[..retained]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(transport_failed()),
        }
    }
    Ok(())
}

fn advertised(
    repo_path: &str,
    remote_name: &str,
    branch_ref: &str,
    url: &str,
    interactive: bool,
) -> Result<Option<Oid>, Error> {
    let mut command = git(repo_path, interactive);
    command.arg(LS_REMOTE).arg(HEADS_FLAG).arg(ARGUMENT_END).arg(remote_name).arg(branch_ref);
    let output = run(&mut command, LS_REMOTE, &|| false, None, interactive)
        .map_err(|error| classify_network_error(error, url))?;
    if output.stdout.len() as u64 > MAX_ADVERTISEMENT_BYTES {
        return Err(Error::RemoteTransport { reason: SSH_OUTPUT_LIMIT });
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| Error::RemoteTransport { reason: SSH_ADVERTISEMENT_INVALID })?;
    let mut advertised = None;
    for line in text.lines() {
        let (oid, name) = line
            .split_once('\t')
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
        if let (Some(name), Some(oid)) = (reference.name(), reference.target()) {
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
    let user = url_user(url);
    let port = url_port(url);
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
        let path = expand_identity(path, &configured, identity.host(), repository_directory)?;
        if !path.is_file() || std::fs::File::open(path).is_err() {
            return Err(Error::RemoteTransport { reason: SSH_IDENTITY_UNAVAILABLE });
        }
    }
    Ok(())
}

struct SshConfig {
    identities: Vec<String>,
    hostname: String,
    user: String,
    port: String,
}

fn url_user(url: &str) -> Option<&str> {
    let authority = url.split_once("://").map_or(url, |(_, remainder)| remainder);
    let authority = authority.split_once('/').map_or(authority, |(host, _)| host);
    authority.split_once('@').map(|(user, _)| user)
}

fn url_port(url: &str) -> Option<&str> {
    let authority = url.strip_prefix("ssh://")?.split('/').next()?;
    authority.rsplit_once(':').map(|(_, port)| port)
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
    let output = run(&mut command, SSH, &|| false, None, false)?;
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
        hostname: value("hostname ")?,
        user: value("user ")?,
        port: value("port ")?,
    })
}

fn expand_identity(
    path: &str,
    config: &SshConfig,
    original_host: &str,
    repository_directory: &Path,
) -> Result<PathBuf, Error> {
    let home =
        std::env::var_os(HOME).ok_or(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })?;
    let home = PathBuf::from(home);
    let mut expanded = String::new();
    let mut chars = path.chars();
    while let Some(character) = chars.next() {
        if character != '%' {
            expanded.push(character);
            continue;
        }
        let token =
            chars.next().ok_or(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })?;
        match token {
            '%' => expanded.push('%'),
            'h' => expanded.push_str(&config.hostname),
            'n' => expanded.push_str(original_host),
            'r' => expanded.push_str(&config.user),
            'p' => expanded.push_str(&config.port),
            'd' => expanded.push_str(&home.to_string_lossy()),
            _ => return Err(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE }),
        }
    }
    if let Some(rest) = expanded.strip_prefix("~/") {
        return Ok(home.join(rest));
    }
    if let Some((user, rest)) = expanded.strip_prefix('~').and_then(|value| value.split_once('/')) {
        return Ok(user_home(user)?.join(rest));
    }
    let expanded = PathBuf::from(expanded);
    if expanded.is_absolute() {
        return Ok(expanded);
    }
    Ok(repository_directory.join(expanded))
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
    if status != 0 || result.is_null() {
        return Err(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE });
    }
    let directory_pointer = unsafe { (*result).pw_dir };
    if directory_pointer.is_null() {
        return Err(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE });
    }
    let directory = unsafe { CStr::from_ptr(directory_pointer) };
    Ok(PathBuf::from(OsStr::from_bytes(directory.to_bytes())))
}
