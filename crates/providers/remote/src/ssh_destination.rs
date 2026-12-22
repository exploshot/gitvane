use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use agents::{ChildCaptureError, ChildCaptureOptions, capture_child};
use shared_errors::RemoteConnectError as Error;
use shared_types::remote_connect::SSH_CONFIG_PORT;
use shared_types::remote_consent::RemoteDeploymentTarget;

use crate::ssh_invocation::hardened_arguments;
use crate::ssh_spawn::spawn_with_retry;

#[path = "ssh_destination_capture.rs"]
mod capture;

use capture::OUTPUT_LIMIT;

type Result<T> = std::result::Result<T, Error>;
const CONFIG_LIMIT: Duration = Duration::from_secs(10);
// see NGG-861/NGG-455: a forked sibling holding a write fd gives ETXTBSY.

pub fn resolve_ssh_deployment_target(
    ssh_binary: &Path,
    target: &RemoteDeploymentTarget,
) -> Result<RemoteDeploymentTarget> {
    let mut command = Command::new(ssh_binary);
    command.arg("-G");
    command.args(hardened_arguments());
    if target.port() != SSH_CONFIG_PORT {
        command.arg("-p").arg(target.port().to_string());
    }
    if let Some(user) = target.user() {
        command.arg("-l").arg(user);
    }
    command.arg("--").arg(target.host()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = spawn_with_retry(|| command.spawn()).map_err(|_| Error::ConsentUnreadable)?;
    let captured = capture_child(
        &mut child,
        ChildCaptureOptions {
            input: None,
            max_output_bytes: OUTPUT_LIMIT,
            truncate: false,
            timeout: Some(CONFIG_LIMIT),
            drain_timeout: CONFIG_LIMIT,
            cancelled: None,
        },
    );
    let captured = match captured {
        Ok(captured) => captured,
        Err(ChildCaptureError::OutputLimit) => {
            return Err(capture::oversized_after_cleanup(stop(&mut child)));
        }
        Err(
            ChildCaptureError::Cancelled
            | ChildCaptureError::TimedOut
            | ChildCaptureError::DrainExpired
            | ChildCaptureError::Io(_),
        ) => {
            stop(&mut child)?;
            return Err(Error::ConsentUnreadable);
        }
    };
    let status = captured.status;
    let bytes = &captured.stdout.bytes;
    if !status.success() {
        return Err(Error::ConsentUnreadable);
    }
    let output = std::str::from_utf8(bytes).map_err(|_| Error::ConsentUnreadable)?;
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
            "port" => {
                let parsed = value
                    .parse::<std::num::NonZeroU16>()
                    .map_err(|source| Error::InvalidSshPort { source })?;
                port = Some(parsed.get());
            }
            "proxycommand" if value != "none" => proxy_command = Some(value.to_owned()),
            "proxyjump" if value != "none" => proxy_jump = Some(value.to_owned()),
            _ => {}
        }
    }
    RemoteDeploymentTarget::new(
        host.ok_or(Error::ConsentUnreadable)?,
        Some(user.ok_or(Error::ConsentUnreadable)?),
        port.ok_or(Error::ConsentUnreadable)?,
    )
    .and_then(|target| target.with_proxy_command(proxy_command))
    .and_then(|target| target.with_proxy_jump(proxy_jump))
    .map_err(|_| Error::ConsentUnreadable)
}

fn stop(child: &mut Child) -> Result<()> {
    if child.try_wait().map_err(|_| Error::ConsentUnreadable)?.is_none() {
        child.kill().map_err(|_| Error::ConsentUnreadable)?;
    }
    child.wait().map_err(|_| Error::ConsentUnreadable)?;
    Ok(())
}
