use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use shared_errors::RemoteConnectError as Error;
use shared_types::remote_connect::SSH_CONFIG_PORT;
use shared_types::remote_consent::RemoteDeploymentTarget;

use crate::ssh_invocation::HARDENED_SSH_ARGUMENTS;

type Result<T> = std::result::Result<T, Error>;
const CONFIG_LIMIT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const OUTPUT_LIMIT: u64 = 16 * 1024;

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
    let mut output = tempfile::tempfile().map_err(|_| Error::ConsentUnreadable)?;
    let writer = output.try_clone().map_err(|_| Error::ConsentUnreadable)?;
    let mut child = command
        .arg("--")
        .arg(target.host())
        .stdout(Stdio::from(writer))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::ConsentUnreadable)?;
    let deadline = Instant::now() + CONFIG_LIMIT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Err(_) => {
                stop(&mut child)?;
                return Err(Error::ConsentUnreadable);
            }
            Ok(None) if Instant::now() >= deadline => {
                stop(&mut child)?;
                return Err(Error::ConsentUnreadable);
            }
            Ok(None) => thread::sleep(POLL_INTERVAL),
        }
    };
    if !status.success()
        || output.metadata().map_err(|_| Error::ConsentUnreadable)?.len() > OUTPUT_LIMIT
    {
        return Err(Error::ConsentUnreadable);
    }
    output.seek(SeekFrom::Start(0)).map_err(|_| Error::ConsentUnreadable)?;
    let mut bytes = Vec::new();
    output.read_to_end(&mut bytes).map_err(|_| Error::ConsentUnreadable)?;
    let output = std::str::from_utf8(&bytes).map_err(|_| Error::ConsentUnreadable)?;
    let mut host = None;
    let mut user = None;
    let mut port = None;
    let mut proxy_command = None;
    let mut proxy_jump = None;
    for line in output.lines() {
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        match key {
            "hostname" => host = Some(value.to_owned()),
            "user" => user = Some(value.to_owned()),
            "port" => port = value.parse::<u16>().ok(),
            "proxycommand" if value != "none" => proxy_command = Some(value.to_owned()),
            "proxyjump" if value != "none" => proxy_jump = Some(value.to_owned()),
            _ => {}
        }
    }
    RemoteDeploymentTarget::new(
        host.ok_or(Error::ConsentUnreadable)?,
        Some(user.ok_or(Error::ConsentUnreadable)?),
        port.filter(|port| *port != SSH_CONFIG_PORT).ok_or(Error::ConsentUnreadable)?,
    )
    .and_then(|target| target.with_proxy_command(proxy_command))
    .and_then(|target| target.with_proxy_jump(proxy_jump))
    .map_err(|_| Error::ConsentUnreadable)
}

fn stop(child: &mut std::process::Child) -> Result<()> {
    let kill = child.kill();
    let reap = child.wait();
    kill.map_err(|_| Error::ConsentUnreadable)?;
    reap.map_err(|_| Error::ConsentUnreadable)?;
    Ok(())
}
