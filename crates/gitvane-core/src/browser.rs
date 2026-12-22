use std::process::{Child, Command, Stdio};
use std::time::Duration;

use shared_errors::{Error, Result};

const STARTUP_WINDOW: Duration = Duration::from_millis(500);
const STARTUP_POLL: Duration = Duration::from_millis(10);
const OPEN_FAILED: &str = "the system browser could not be opened";

pub fn open(url: &str) -> Result<()> {
    let parsed =
        url::Url::parse(url).map_err(|error| Error::Validation { reason: error.to_string() })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(Error::Validation { reason: OPEN_FAILED.to_owned() });
    }
    let commands = match std::env::var_os("BROWSER") {
        Some(browser) => {
            let mut command = Command::new(browser);
            command.arg(url);
            vec![command]
        }
        None => open::commands(url),
    };
    launch(commands)
}

enum LaunchFailure {
    Spawn(Error),
    Exit(Error),
}

pub fn launch(commands: impl IntoIterator<Item = Command>) -> Result<()> {
    let mut failure = LaunchFailure::Spawn(Error::Ipc { detail: OPEN_FAILED.to_owned() });
    for mut command in commands {
        match launch_command(&mut command) {
            Ok(()) => return Ok(()),
            Err(error) => {
                failure = match failure {
                    LaunchFailure::Exit(_) => failure,
                    LaunchFailure::Spawn(_) => error,
                }
            }
        }
    }
    match failure {
        LaunchFailure::Spawn(error) | LaunchFailure::Exit(error) => Err(error),
    }
}

fn launch_command(command: &mut Command) -> std::result::Result<(), LaunchFailure> {
    let failed =
        |error| LaunchFailure::Spawn(Error::Ipc { detail: format!("{OPEN_FAILED}: {error}") });
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    let (sender, receiver) = std::sync::mpsc::channel::<Child>();
    if let Err(error) =
        std::thread::Builder::new().spawn(move || receiver.recv().map(|mut child| child.wait()))
    {
        child.kill().map_err(failed)?;
        child.wait().map_err(failed)?;
        return Err(failed(error));
    }
    let deadline = std::time::Instant::now() + STARTUP_WINDOW;
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(LaunchFailure::Exit(Error::Ipc {
                    detail: format!("{OPEN_FAILED}: {status}"),
                }));
            }
            Err(error) => break Err(failed(error)),
            Ok(None) => {}
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break Ok(());
        }
        std::thread::sleep(remaining.min(STARTUP_POLL));
    };
    sender
        .send(child)
        .map_err(|error| LaunchFailure::Spawn(Error::Ipc { detail: error.to_string() }))?;
    result
}
