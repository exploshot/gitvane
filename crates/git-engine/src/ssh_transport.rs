use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use git2::{Oid, Repository};
use shared_errors::Error;

use super::{
    classify_remote_url, is_fast_forward, push_url, RemoteEndpoint, TransportCheckpointPhase,
};
use crate::credentials::{RemoteIdentity, RemoteScheme};
use shared_types::{DeleteRemoteBranchOutcome, FetchOutcome, FetchRequest, PushOutcome, RefUpdate};

const GIT: &str = "git";
const SSH: &str = "ssh";
const FETCH: &str = "fetch";
const PUSH: &str = "push";
const LS_REMOTE: &str = "ls-remote";
const SSH_CONFIG_QUERY: &str = "-G";
const SSH_EMPTY_CONFIG: &str = "/dev/null";
const GIT_SSH_COMMAND: &str = "GIT_SSH_COMMAND";
const GIT_SSH: &str = "GIT_SSH";
const GIT_ASKPASS: &str = "GIT_ASKPASS";
const SSH_ASKPASS: &str = "SSH_ASKPASS";
#[cfg(unix)]
const SSH_ASKPASS_REQUIRE: &str = "SSH_ASKPASS_REQUIRE";
#[cfg(unix)]
const SSH_ASKPASS_FORCE: &str = "force";
const CORE_SSH_COMMAND: &str = "core.sshCommand";
const HOME: &str = "HOME";
const SSH_IDENTITY_UNAVAILABLE: &str = "configured SSH identity is missing or unreadable";
const SSH_CONFIG_UNAVAILABLE: &str = "SSH configuration could not be resolved";
const SSH_TRANSPORT_FAILED: &str = "SSH transport command failed";
const SSH_ADVERTISEMENT_INVALID: &str = "SSH remote advertised an invalid branch";
const SSH_REF_SNAPSHOT_FAILED: &str = "SSH reference snapshot failed";
const SSH_OUTPUT_LIMIT: &str = "SSH command output exceeded the limit";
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
    remote_name: &str,
    refspecs: &[String],
    request: &FetchRequest,
    cancelled: &dyn Fn() -> bool,
    checkpoint: Option<&dyn Fn(TransportCheckpointPhase) -> Result<(), Error>>,
) -> Result<(FetchOutcome, bool), Error> {
    let outcome = || FetchOutcome { remote_name: remote_name.to_owned(), updates: Vec::new() };
    if cancelled() {
        return Ok((outcome(), false));
    }
    let remote = repo.find_remote(remote_name).map_err(|error| super::git_err(FETCH, error))?;
    prepare(repo, super::fetch_url(&remote)?)?;
    let before = references(repo)?;
    if let Some(checkpoint) = checkpoint {
        checkpoint(TransportCheckpointPhase::FetchBeforeTipUpdate)?;
        checkpoint(TransportCheckpointPhase::FetchBeforeTipUpdate)?;
    }
    if cancelled() {
        return Ok((outcome(), false));
    }
    let mut command = git(repo_path);
    command.arg(FETCH);
    command.arg(if request.prune { "--prune" } else { "--no-prune" });
    command.arg(if request.download_tags { "--tags" } else { "--no-tags" });
    command.arg("--").arg(remote_name).args(refspecs);
    run(&mut command, FETCH)?;
    let after = references(repo)?;
    let mut updates: Vec<RefUpdate> = after
        .iter()
        .filter_map(|(ref_name, new_oid)| {
            let old_oid = match before.get(ref_name) {
                Some(oid) => *oid,
                None => Oid::zero(),
            };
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

pub(super) fn push(
    repo: &Repository,
    repo_path: &str,
    remote_name: &str,
    branch_name: &str,
    branch_ref: &str,
    local_oid: Oid,
    force: bool,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
) -> Result<PushOutcome, Error> {
    let remote = repo.find_remote(remote_name).map_err(|error| super::git_err(PUSH, error))?;
    prepare(repo, push_url(&remote)?)?;
    let advertised_oid = advertised(repo_path, remote_name, branch_ref)?;
    if let Some(remote_oid) = advertised_oid {
        if !force && !is_fast_forward(repo, local_oid, remote_oid)? {
            return Err(Error::PushNonFastForward {
                remote_name: remote_name.to_owned(),
                branch_name: branch_name.to_owned(),
                remote_oid: Some(remote_oid.to_string()),
                local_oid: local_oid.to_string(),
            });
        }
    }
    checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
    checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
    let mut command = git(repo_path);
    command.arg(PUSH);
    if force {
        command.arg("--force");
    }
    command.arg("--").arg(remote_name).arg(format!("{branch_ref}:{branch_ref}"));
    run(&mut command, PUSH)?;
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
    branch_name: &str,
    branch_ref: &str,
    expected_oid: Oid,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
) -> Result<DeleteRemoteBranchOutcome, Error> {
    let remote = repo.find_remote(remote_name).map_err(|error| super::git_err(PUSH, error))?;
    prepare(repo, push_url(&remote)?)?;
    let observed = advertised(repo_path, remote_name, branch_ref)?;
    if observed != Some(expected_oid) {
        return Err(Error::RemoteBranchDeleteRefused {
            remote_name: remote_name.to_owned(),
            branch_name: branch_name.to_owned(),
            expected_remote_oid: expected_oid.to_string(),
            advertised_remote_oid: observed.map(|oid| oid.to_string()),
        });
    }
    checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
    checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
    let mut command = git(repo_path);
    command
        .arg(PUSH)
        .arg(format!("--force-with-lease={branch_ref}:{expected_oid}"))
        .arg("--")
        .arg(remote_name)
        .arg(format!(":{branch_ref}"));
    run(&mut command, PUSH)?;
    Ok(DeleteRemoteBranchOutcome {
        remote_name: remote_name.to_owned(),
        branch_name: branch_name.to_owned(),
        deleted_remote_oid: expected_oid.to_string(),
    })
}

fn git(repo_path: &str) -> Command {
    let mut command = Command::new(GIT);
    command.arg("-C").arg(repo_path);
    let ssh_askpass = std::env::var_os(SSH_ASKPASS);
    let git_askpass = std::env::var_os(GIT_ASKPASS);
    if ssh_askpass.is_none() {
        if let Some(script) = &git_askpass {
            command.env(SSH_ASKPASS, script);
        }
    }
    #[cfg(unix)]
    if (ssh_askpass.is_some() || git_askpass.is_some())
        && std::env::var_os(SSH_ASKPASS_REQUIRE).is_none()
        && std::fs::File::open("/dev/tty").is_err()
    {
        command.env(SSH_ASKPASS_REQUIRE, SSH_ASKPASS_FORCE);
    }
    command
}

fn run(command: &mut Command, operation: &'static str) -> Result<(), Error> {
    let status = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|_| Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED })?;
    if !status.success() {
        return Err(Error::Git { operation, detail: SSH_TRANSPORT_FAILED.to_owned() });
    }
    Ok(())
}

fn advertised(repo_path: &str, remote_name: &str, branch_ref: &str) -> Result<Option<Oid>, Error> {
    let mut command = git(repo_path);
    command.arg(LS_REMOTE).arg("--heads").arg("--").arg(remote_name).arg(branch_ref);
    let output = bounded_output(&mut command, MAX_ADVERTISEMENT_BYTES)?;
    if !output.status.success() {
        return Err(Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED });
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
    let configured = ssh_config(identity.host(), None)?;
    let defaults = ssh_config(identity.host(), Some(Path::new(SSH_EMPTY_CONFIG)))?;
    let repository_directory = match repo.workdir() {
        Some(path) => path,
        None => repo.path(),
    };
    for path in configured.difference(&defaults) {
        let path = expand_home(path, repository_directory)?;
        if !path.is_file() || std::fs::File::open(path).is_err() {
            return Err(Error::RemoteTransport { reason: SSH_IDENTITY_UNAVAILABLE });
        }
    }
    Ok(())
}

fn ssh_config(
    host: &str,
    config: Option<&Path>,
) -> Result<std::collections::BTreeSet<String>, Error> {
    let mut command = Command::new(SSH);
    if let Some(path) = config {
        command.arg("-F").arg(path);
    }
    command.arg(SSH_CONFIG_QUERY).arg(host);
    let output = bounded_output(&mut command, MAX_SSH_CONFIG_BYTES)?;
    if !output.status.success() {
        return Err(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE });
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })?;
    Ok(text
        .lines()
        .filter_map(|line| line.strip_prefix(SSH_IDENTITY_KEY))
        .filter(|path| *path != "none")
        .map(str::to_owned)
        .collect())
}

fn bounded_output(command: &mut Command, limit: u64) -> Result<Output, Error> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED })?;
    let mut stdout = Vec::new();
    let reader =
        child.stdout.take().ok_or(Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED })?;
    if reader.take(limit + 1).read_to_end(&mut stdout).is_err() {
        child.kill().map_err(|_| Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED })?;
        child.wait().map_err(|_| Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED })?;
        return Err(Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED });
    }
    if stdout.len() as u64 > limit {
        child.kill().map_err(|_| Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED })?;
        child.wait().map_err(|_| Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED })?;
        return Err(Error::RemoteTransport { reason: SSH_OUTPUT_LIMIT });
    }
    let status =
        child.wait().map_err(|_| Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED })?;
    Ok(Output { status, stdout, stderr: Vec::new() })
}

fn expand_home(path: &str, repository_directory: &Path) -> Result<PathBuf, Error> {
    if let Some(rest) = path.strip_prefix("~/") {
        let home = std::env::var_os(HOME)
            .ok_or(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })?;
        return Ok(PathBuf::from(home).join(rest));
    }
    let path = PathBuf::from(path);
    if path.is_absolute() {
        return Ok(path);
    }
    Ok(repository_directory.join(path))
}
