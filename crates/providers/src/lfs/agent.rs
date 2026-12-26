use std::fmt::Display;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use git_engine::{LfsObject, LfsServer, TransferAgent};
use rustix::process::{Pid, Signal, kill_process_group};
use shared_errors::{Error, Result};
use shared_types::text_safety::sanitize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

use super::{BatchResponseAction, LFS_OPERATION_DOWNLOAD, LfsProgress, download_timeout};

const OPERATION: &str = "lfs_transfer_program";
const INIT: &str = "init";
const PROGRESS: &str = "progress";
const COMPLETE: &str = "complete";
const TERMINATE: &str = "terminate";
const LINE_END: u8 = b'\n';
const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_MESSAGE_CHARACTERS: usize = 300;
const SILENCE_LIMIT: Duration = Duration::from_secs(10 * 60);
const EXTRA_OBJECT_TIME: Duration = Duration::from_secs(60 * 60);
const EXIT_LIMIT: Duration = Duration::from_secs(30);
const SILENT: &str = "did not answer in time";
const ENDED: &str = "ended before it answered";
const TOO_LONG: &str = "sent an answer that is too long";
const TOO_MUCH: &str = "sent too much output for one file";
const NOT_AN_ANSWER: &str = "sent an answer that cannot be read";
const UNEXPECTED: &str = "sent an answer that does not belong to the requested file";
const NO_FILE: &str = "named no file";
const UNUSABLE_FILE: &str = "named a file that cannot be used";
const NO_PIPES: &str = "has no input or output";

#[derive(serde::Serialize)]
struct Start<'a> {
    event: &'static str,
    operation: &'static str,
    remote: &'a str,
    concurrent: bool,
    concurrenttransfers: u32,
}

#[derive(serde::Serialize)]
struct Request<'a> {
    event: &'static str,
    oid: &'a str,
    size: u64,
    action: Option<&'a BatchResponseAction>,
}

#[derive(serde::Serialize)]
struct End {
    event: &'static str,
}

#[derive(serde::Deserialize)]
struct Answer {
    #[serde(default)]
    event: String,
    #[serde(default)]
    oid: String,
    #[serde(default, rename = "bytesSoFar")]
    bytes_so_far: u64,
    #[serde(default)]
    path: Option<PathBuf>,
    #[serde(default)]
    error: Option<Failure>,
}

#[derive(serde::Deserialize)]
struct Failure {
    #[serde(default)]
    message: String,
}

pub fn is_program_failure(error: &Error) -> bool {
    matches!(error, Error::Git { operation: OPERATION, .. })
}

pub struct AgentProcess {
    name: String,
    child: Child,
    group: Option<Pid>,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Drop for AgentProcess {
    fn drop(&mut self) {
        if let Some(group) = self.group
            && let Err(error) = kill_process_group(group, Signal::KILL)
        {
            tracing::debug!(%error, "the Git LFS transfer program had ended already");
        }
    }
}

impl AgentProcess {
    pub async fn start(server: &LfsServer, agent: &TransferAgent) -> Result<Self> {
        let failed = |detail: &dyn Display| failure(agent.name(), detail);
        let mut command = Command::from(server.agent_command(agent)?);
        let mut child = command.stderr(Stdio::null()).spawn().map_err(|error| failed(&error))?;
        let group = child.id().and_then(|id| i32::try_from(id).ok()).and_then(Pid::from_raw);
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(failed(&NO_PIPES));
        };
        let mut process = Self {
            name: agent.name().to_owned(),
            child,
            group,
            input: Some(input),
            output: BufReader::new(output),
        };
        process
            .send(&Start {
                event: INIT,
                operation: LFS_OPERATION_DOWNLOAD,
                remote: server.remote_name(),
                concurrent: false,
                concurrenttransfers: server.parallel_transfers(),
            })
            .await?;
        match process.answer().await?.0.error {
            Some(refused) => Err(process.told(&refused)),
            None => Ok(process),
        }
    }

    pub async fn download(
        &mut self,
        object: &LfsObject,
        action: Option<&BatchResponseAction>,
        progress: &dyn LfsProgress,
    ) -> Result<Result<PathBuf>> {
        let limit = EXTRA_OBJECT_TIME + download_timeout(object.size());
        match timeout(limit, self.transfer(object, action, progress)).await {
            Ok(answered) => answered,
            Err(_) => Err(self.failure(SILENT)),
        }
    }

    async fn transfer(
        &mut self,
        object: &LfsObject,
        action: Option<&BatchResponseAction>,
        progress: &dyn LfsProgress,
    ) -> Result<Result<PathBuf>> {
        let event = LFS_OPERATION_DOWNLOAD;
        self.send(&Request { event, oid: object.oid(), size: object.size(), action }).await?;
        let mut received = 0;
        loop {
            let (answer, bytes) = self.answer().await?;
            received += bytes;
            if received > MAX_OUTPUT_BYTES {
                return Err(self.failure(TOO_MUCH));
            }
            if answer.oid != object.oid() {
                return Err(self.failure(UNEXPECTED));
            }
            match (answer.event.as_str(), answer.error) {
                (PROGRESS, _) => progress.received(answer.bytes_so_far.min(object.size())),
                (COMPLETE, Some(refused)) => return Ok(Err(self.told(&refused))),
                (COMPLETE, None) => {
                    let named = answer.path.filter(|path| !path.as_os_str().is_empty());
                    return Ok(named.ok_or_else(|| self.failure(NO_FILE)));
                }
                _ => return Err(self.failure(UNEXPECTED)),
            }
        }
    }

    pub fn unusable_file(&self) -> Error {
        self.failure(UNUSABLE_FILE)
    }

    pub async fn finish(mut self) -> Result<()> {
        self.send(&End { event: TERMINATE }).await?;
        self.input = None;
        let ended = timeout(EXIT_LIMIT, self.child.wait()).await;
        ended.map_err(|_| self.failure(SILENT))?.map_err(|error| self.failure(error))?;
        self.group = None;
        Ok(())
    }

    async fn send(&mut self, message: &impl serde::Serialize) -> Result<()> {
        let mut line = serde_json::to_vec(message).map_err(|error| self.failure(error))?;
        line.push(LINE_END);
        let Some(input) = &mut self.input else { return Err(self.failure(NO_PIPES)) };
        let written = timeout(SILENCE_LIMIT, input.write_all(&line)).await;
        written.map_err(|_| self.failure(SILENT))?.map_err(|_| self.failure(ENDED))
    }

    async fn answer(&mut self) -> Result<(Answer, usize)> {
        let mut line = Vec::new();
        let mut bounded = (&mut self.output).take(MAX_LINE_BYTES as u64 + 1);
        let read = timeout(SILENCE_LIMIT, bounded.read_until(LINE_END, &mut line)).await;
        let read = read.map_err(|_| self.failure(SILENT))?.map_err(|error| self.failure(error))?;
        if read == 0 {
            return Err(self.failure(ENDED));
        }
        if read > MAX_LINE_BYTES {
            return Err(self.failure(TOO_LONG));
        }
        let answer = serde_json::from_slice(&line).map_err(|_| self.failure(NOT_AN_ANSWER))?;
        Ok((answer, read))
    }

    fn told(&self, refused: &Failure) -> Error {
        let message: String = refused.message.chars().take(MAX_MESSAGE_CHARACTERS).collect();
        self.failure(format_args!("reported: {}", sanitize(&message)))
    }

    fn failure(&self, detail: impl Display) -> Error {
        failure(&self.name, &detail)
    }
}

fn failure(name: &str, detail: &dyn Display) -> Error {
    let detail = format!("the Git LFS transfer program '{name}' {detail}");
    Error::Git { operation: OPERATION, detail }
}
