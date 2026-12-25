use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use shared_types::remote_connect::{HOST_BYTES, SSH_CONFIG_PORT, USER_BYTES, ssh_label};
use tokio::process::Command;

use crate::ssh_capture::{self, CONNECT_TIMEOUT_SECONDS};

const EXECUTABLE_BITS: u32 = 0o111;
const SERVER_ALIVE_INTERVAL_SECONDS: u64 = 5;
const SERVER_ALIVE_COUNT_MAX: u64 = 3;

pub enum SshInvocationError {
    InvalidRequest { field: &'static str },
    HostTrustUnusable { reason: &'static str },
    Io { operation: &'static str, source: std::io::Error },
}

const HARDENED_SSH_ARGUMENTS: [&str; 21] = [
    "-T",
    "-o",
    "StrictHostKeyChecking=yes",
    "-o",
    "BatchMode=yes",
    "-o",
    "UpdateHostKeys=no",
    "-o",
    "ForwardAgent=no",
    "-o",
    "ForwardX11=no",
    "-o",
    "ControlMaster=no",
    "-o",
    "ControlPath=none",
    "-o",
    "PermitLocalCommand=no",
    "-o",
    "RemoteCommand=none",
    "-o",
    "ForkAfterAuthentication=no",
];

pub(crate) fn add_hardened_arguments(command: &mut Command) {
    command.args(hardened_arguments());
}

pub(crate) fn add_liveness_options(command: &mut Command) {
    command.args(liveness_options());
}

pub(crate) fn hardened_arguments() -> Vec<String> {
    HARDENED_SSH_ARGUMENTS
        .iter()
        .map(|argument| (*argument).to_owned())
        .chain(liveness_options())
        .collect()
}

fn liveness_options() -> Vec<String> {
    [
        format!("ConnectTimeout={CONNECT_TIMEOUT_SECONDS}"),
        format!("ServerAliveInterval={SERVER_ALIVE_INTERVAL_SECONDS}"),
        format!("ServerAliveCountMax={SERVER_ALIVE_COUNT_MAX}"),
    ]
    .into_iter()
    .flat_map(|option| ["-o".to_owned(), option])
    .collect()
}

pub(crate) fn validate(
    host: &str,
    user: Option<&str>,
    timeout: Duration,
    timeout_limit: Duration,
    known_hosts: &Path,
    ssh_binary: &Path,
) -> Result<(), SshInvocationError> {
    validate_identity(host, user)?;
    validate_security(timeout, timeout_limit, known_hosts, ssh_binary)
}

pub fn validate_identity(host: &str, user: Option<&str>) -> Result<(), SshInvocationError> {
    if !ssh_label(host, HOST_BYTES) {
        return Err(SshInvocationError::InvalidRequest { field: "host" });
    }
    if user.is_some_and(|user| !ssh_label(user, USER_BYTES)) {
        return Err(SshInvocationError::InvalidRequest { field: "user" });
    }
    Ok(())
}

pub(crate) fn validate_security(
    timeout: Duration,
    timeout_limit: Duration,
    known_hosts: &Path,
    ssh_binary: &Path,
) -> Result<(), SshInvocationError> {
    if timeout.is_zero() || timeout > timeout_limit {
        return Err(SshInvocationError::InvalidRequest { field: "timeout" });
    }
    ssh_capture::trusted_anchor(known_hosts)
        .map_err(|refusal| SshInvocationError::HostTrustUnusable { reason: refusal.reason })?;
    if !ssh_binary.is_absolute() || !ssh_binary.is_file() {
        return Err(SshInvocationError::InvalidRequest { field: "ssh_binary" });
    }
    let metadata = ssh_binary
        .metadata()
        .map_err(|source| SshInvocationError::Io { operation: "inspect_ssh_binary", source })?;
    if metadata.permissions().mode() & EXECUTABLE_BITS == 0 {
        return Err(SshInvocationError::InvalidRequest { field: "ssh_binary" });
    }
    Ok(())
}

pub(crate) fn command(ssh_binary: &Path, port: u16, user: Option<&str>, host: &str) -> Command {
    let mut command = Command::from(shared_types::child_environment::command(ssh_binary));
    add_hardened_arguments(&mut command);
    add_port(&mut command, port);
    if let Some(user) = user {
        command.arg("-l").arg(user);
    }
    command.arg("--").arg(host);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    command
}

pub(crate) fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(crate) fn add_port(command: &mut Command, port: u16) {
    if port != SSH_CONFIG_PORT {
        command.arg("-p").arg(port.to_string());
    }
}

pub(crate) fn add_pinned_host(
    command: &mut Command,
    host: &str,
    proxy_command: Option<&str>,
    proxy_jump: Option<&str>,
) {
    command.arg("-o").arg(format!("HostName={host}"));
    match (proxy_command, proxy_jump) {
        (Some(proxy_command), _) => {
            command.arg("-o").arg(format!("ProxyCommand={proxy_command}"));
        }
        (None, Some(proxy_jump)) => {
            command.arg("-o").arg(format!("ProxyJump={proxy_jump}"));
        }
        (None, None) => {
            command.arg("-o").arg("ProxyCommand=none");
        }
    }
}
