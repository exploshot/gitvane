use std::io::Read;
use std::path::Path;
use std::process::{ChildStdout, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase};
use shared_types::remote_connect::SSH_CONFIG_PORT;
use shared_types::remote_consent::RemoteDeploymentTarget;

use crate::ssh_invocation::HARDENED_SSH_ARGUMENTS;

type Result<T> = std::result::Result<T, Error>;
const CONFIG_LIMIT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const OUTPUT_LIMIT: usize = 16 * 1024;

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
    let mut child = command
        .arg("--")
        .arg(target.host())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::ConsentUnreadable)?;
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            stop(&mut child)?;
            return Err(Error::ConsentUnreadable);
        }
    };
    let reader = match thread::Builder::new().spawn(move || read_output(stdout)) {
        Ok(reader) => reader,
        Err(_) => {
            stop(&mut child)?;
            return Err(Error::ConsentUnreadable);
        }
    };
    let deadline = Instant::now() + CONFIG_LIMIT;
    let bytes = loop {
        if reader.is_finished() {
            let captured = match reader.join() {
                Ok(captured) => captured,
                Err(_) => {
                    stop(&mut child)?;
                    return Err(Error::ConsentUnreadable);
                }
            };
            let (bytes, exceeded) = match captured {
                Ok(result) => result,
                Err(_) => {
                    stop(&mut child)?;
                    return Err(Error::ConsentUnreadable);
                }
            };
            if exceeded {
                stop(&mut child)?;
                return Err(Error::OutputTooLarge { phase: RemoteConnectPhase::Capability });
            }
            break bytes;
        }
        if Instant::now() >= deadline {
            stop(&mut child)?;
            return Err(Error::ConsentUnreadable);
        }
        thread::sleep(POLL_INTERVAL);
    };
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

fn read_output(stdout: ChildStdout) -> std::io::Result<(Vec<u8>, bool)> {
    let mut bounded = stdout.take(OUTPUT_LIMIT as u64);
    let mut bytes = Vec::with_capacity(OUTPUT_LIMIT);
    bounded.read_to_end(&mut bytes)?;
    let mut stdout = bounded.into_inner();
    let mut extra = [0];
    let exceeded = stdout.read(&mut extra)? != 0;
    Ok((bytes, exceeded))
}

fn stop(child: &mut std::process::Child) -> Result<()> {
    if child.try_wait().map_err(|_| Error::ConsentUnreadable)?.is_none() {
        child.kill().map_err(|_| Error::ConsentUnreadable)?;
    }
    child.wait().map_err(|_| Error::ConsentUnreadable)?;
    Ok(())
}
