use std::io::ErrorKind;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
use shared_errors::RemoteConnectError as Error;
use shared_types::remote_connect::SSH_CONFIG_PORT;
use shared_types::remote_consent::RemoteDeploymentTarget;

use crate::ssh_invocation::HARDENED_SSH_ARGUMENTS;

#[path = "ssh_destination_capture.rs"]
mod capture;

use capture::{read_available, CaptureState, OUTPUT_LIMIT};

type Result<T> = std::result::Result<T, Error>;
const CONFIG_LIMIT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
// see NGG-861/NGG-455: a forked sibling holding a write fd gives ETXTBSY.
const SPAWN_ATTEMPTS: usize = 4;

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
    command.arg("--").arg(target.host()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = spawn(&mut command)?;
    let mut stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            stop(&mut child)?;
            return Err(Error::ConsentUnreadable);
        }
    };
    let flags = match fcntl_getfl(&stdout) {
        Ok(flags) => flags,
        Err(_) => {
            stop(&mut child)?;
            return Err(Error::ConsentUnreadable);
        }
    };
    if fcntl_setfl(&stdout, flags | OFlags::NONBLOCK).is_err() {
        stop(&mut child)?;
        return Err(Error::ConsentUnreadable);
    }
    let deadline = Instant::now() + CONFIG_LIMIT;
    let mut bytes = Vec::with_capacity(OUTPUT_LIMIT);
    loop {
        if Instant::now() >= deadline {
            stop(&mut child)?;
            return Err(Error::ConsentUnreadable);
        }
        match read_available(&mut stdout, &mut bytes) {
            Ok(CaptureState::Complete) => break,
            Ok(CaptureState::TooLarge) => {
                return Err(capture::oversized_after_cleanup(stop(&mut child)));
            }
            Ok(CaptureState::Pending) => thread::sleep(POLL_INTERVAL),
            Err(_) => {
                stop(&mut child)?;
                return Err(Error::ConsentUnreadable);
            }
        }
    }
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
    if !status.success() {
        return Err(Error::ConsentUnreadable);
    }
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

fn spawn(command: &mut Command) -> Result<Child> {
    for _ in 1..SPAWN_ATTEMPTS {
        match command.spawn() {
            Ok(child) => return Ok(child),
            Err(error) if error.kind() == ErrorKind::ExecutableFileBusy => {
                thread::sleep(POLL_INTERVAL);
            }
            Err(_) => return Err(Error::ConsentUnreadable),
        }
    }
    command.spawn().map_err(|_| Error::ConsentUnreadable)
}

fn stop(child: &mut Child) -> Result<()> {
    if child.try_wait().map_err(|_| Error::ConsentUnreadable)?.is_none() {
        child.kill().map_err(|_| Error::ConsentUnreadable)?;
    }
    child.wait().map_err(|_| Error::ConsentUnreadable)?;
    Ok(())
}
