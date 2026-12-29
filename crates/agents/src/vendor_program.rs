use crate::vendor_auth_probe::refused;
use shared_errors::{Error, Result};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

const PATH_KEY: &str = "PATH";
const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);
const ANSWER_POLL: Duration = Duration::from_millis(20);
const ANSWER_LIMIT: u64 = 65_536;

#[derive(Clone, Copy)]
pub(crate) enum ErrorOutput {
    Dropped,
    Read,
}

pub(crate) struct VendorProgram {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<std::io::Result<Vec<u8>>>,
    deadline: Instant,
}

impl VendorProgram {
    pub(crate) fn start(
        program: &Path,
        profile: &Path,
        arguments: &[&str],
        environment: impl IntoIterator<Item = (OsString, OsString)>,
        errors: ErrorOutput,
    ) -> Result<Self> {
        let directory = program.parent().ok_or(Error::ModelProviderLoginUnavailable)?;
        let path = std::env::join_paths(
            std::iter::once(directory.to_path_buf()).chain(crate::cli_launch_paths()?),
        )
        .map_err(refused)?;
        let child = shared_types::child_environment::command(program)
            .args(arguments)
            .current_dir(profile.parent().ok_or(Error::ModelProviderLoginUnavailable)?)
            .env_clear()
            .env(PATH_KEY, path)
            .envs(environment)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(match errors {
                ErrorOutput::Dropped => Stdio::null(),
                ErrorOutput::Read => Stdio::piped(),
            })
            .spawn()
            .map_err(refused)?;
        let (sender, lines) = channel();
        let mut running =
            Self { child, input: None, lines, deadline: Instant::now() + ANSWER_TIMEOUT };
        running.input = running.child.stdin.take();
        let output = running.child.stdout.take().ok_or(Error::ModelProviderLoginUnavailable)?;
        read_lines(output, sender.clone())?;
        if let Some(errors) = running.child.stderr.take() {
            read_lines(errors, sender)?;
        }
        Ok(running)
    }

    pub(crate) fn say(&mut self, message: &str) -> Result<()> {
        let input = self.input.as_mut().ok_or(Error::ModelProviderLoginUnavailable)?;
        writeln!(input, "{message}").map_err(refused)
    }

    pub(crate) fn line(&mut self) -> Result<Option<Vec<u8>>> {
        match self.lines.recv_timeout(self.deadline.saturating_duration_since(Instant::now())) {
            Ok(line) => line.map(Some).map_err(refused),
            Err(RecvTimeoutError::Disconnected) => Ok(None),
            Err(RecvTimeoutError::Timeout) => Err(Error::ModelProviderLoginTimedOut),
        }
    }

    pub(crate) fn finish(mut self) -> Result<(ExitStatus, Vec<u8>)> {
        self.input = None;
        let mut answer = Vec::new();
        while let Some(line) = self.line()? {
            answer.extend(line);
            answer.push(b'\n');
        }
        loop {
            if let Some(exit) = self.child.try_wait().map_err(refused)? {
                return Ok((exit, answer));
            }
            if Instant::now() >= self.deadline {
                return Err(Error::ModelProviderLoginTimedOut);
            }
            std::thread::sleep(ANSWER_POLL);
        }
    }
}

impl Drop for VendorProgram {
    fn drop(&mut self) {
        if let Err(error) = self.child.kill().and_then(|()| self.child.wait().map(drop)) {
            eprintln!("model provider program was not stopped: {error}");
        }
    }
}

fn read_lines(
    source: impl Read + Send + 'static,
    lines: Sender<std::io::Result<Vec<u8>>>,
) -> Result<()> {
    std::thread::Builder::new()
        .spawn(move || {
            for line in BufReader::new(source.take(ANSWER_LIMIT)).split(b'\n') {
                let failed = line.is_err();
                if lines.send(line).is_err() || failed {
                    break;
                }
            }
        })
        .map(drop)
        .map_err(refused)
}
