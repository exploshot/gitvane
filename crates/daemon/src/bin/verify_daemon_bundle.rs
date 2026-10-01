#![cfg(unix)]

use std::path::PathBuf;
use std::process::ExitCode;

use providers_remote::verify_daemon_artifact_bundle;
use shared_errors::DaemonArtifactError;
use shared_types::daemon_artifact::DaemonArtifactTarget;

fn main() -> ExitCode {
    match verify() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

const TARGET_ARGUMENT: &str = "target";
const VERSION_ARGUMENT: &str = "version";

fn verify() -> Result<(), DaemonArtifactError> {
    let mut arguments = std::env::args_os().skip(1);
    let path = PathBuf::from(arguments.next().ok_or(DaemonArtifactError::InvalidManifest)?);
    let target =
        arguments.next().ok_or(DaemonArtifactError::InvalidManifest)?.into_string().map_err(
            |value| DaemonArtifactError::InvalidArgumentEncoding {
                argument: TARGET_ARGUMENT,
                value,
            },
        )?;
    let version = arguments
        .next()
        .ok_or(DaemonArtifactError::InvalidExpectedVersion)?
        .into_string()
        .map_err(|value| DaemonArtifactError::InvalidArgumentEncoding {
            argument: VERSION_ARGUMENT,
            value,
        })?;
    if arguments.next().is_some() {
        return Err(DaemonArtifactError::InvalidManifest);
    }
    verify_daemon_artifact_bundle(&path, DaemonArtifactTarget::parse(&target)?, &version)?;
    Ok(())
}
