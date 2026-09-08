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

fn verify() -> Result<(), DaemonArtifactError> {
    let mut arguments = std::env::args_os().skip(1);
    let path = PathBuf::from(arguments.next().ok_or(DaemonArtifactError::InvalidManifest)?);
    let target = arguments
        .next()
        .and_then(|argument| argument.into_string().ok())
        .ok_or(DaemonArtifactError::InvalidManifest)?;
    let version = arguments
        .next()
        .and_then(|argument| argument.into_string().ok())
        .ok_or(DaemonArtifactError::InvalidExpectedVersion)?;
    if arguments.next().is_some() {
        return Err(DaemonArtifactError::InvalidManifest);
    }
    verify_daemon_artifact_bundle(&path, DaemonArtifactTarget::parse(&target)?, &version)?;
    Ok(())
}
