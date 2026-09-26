use std::path::Path;
use std::process::Command;

use shared_errors::RemoteConnectError as Error;
use shared_types::remote_connect::SSH_CONFIG_PORT;
use shared_types::remote_consent::RemoteDeploymentTarget;

use crate::ssh_invocation::HARDENED_SSH_ARGUMENTS;

type Result<T> = std::result::Result<T, Error>;

pub fn resolve_ssh_deployment_target(
    ssh_binary: &Path,
    target: &RemoteDeploymentTarget,
) -> Result<RemoteDeploymentTarget> {
    let mut command = Command::new(ssh_binary);
    command.arg("-G").args(HARDENED_SSH_ARGUMENTS);
    if target.port() != SSH_CONFIG_PORT {
        command.arg("-p").arg(target.port().to_string());
    }
    if let Some(user) = target.user() {
        command.arg("-l").arg(user);
    }
    let output =
        command.arg("--").arg(target.host()).output().map_err(|_| Error::ConsentUnreadable)?;
    if !output.status.success() {
        return Err(Error::ConsentUnreadable);
    }
    let output = std::str::from_utf8(&output.stdout).map_err(|_| Error::ConsentUnreadable)?;
    let mut host = None;
    let mut user = None;
    let mut port = None;
    for line in output.lines() {
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        match key {
            "hostname" => host = Some(value.to_owned()),
            "user" => user = Some(value.to_owned()),
            "port" => port = value.parse::<u16>().ok(),
            _ => {}
        }
    }
    RemoteDeploymentTarget::new(
        host.ok_or(Error::ConsentUnreadable)?,
        Some(user.ok_or(Error::ConsentUnreadable)?),
        port.filter(|port| *port != SSH_CONFIG_PORT).ok_or(Error::ConsentUnreadable)?,
    )
    .map_err(|_| Error::ConsentUnreadable)
}
