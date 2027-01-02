use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use shared_errors::{Error, LoreRefusal, Result};

use crate::message::{
    LINE_END, LoreOutcome, LoreProgress, LoreReply, LoreRequest, MAX_REPLY_BYTES, decode,
};
use crate::{environment, refused};

const MAX_COMPLAINT_BYTES: usize = 4 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(20);

pub struct LoreHelper<'a> {
    pub program: &'a Path,
    pub private: &'a Path,
    pub deadline: Duration,
    pub limit: Duration,
    pub grace: Duration,
}

impl LoreHelper<'_> {
    pub fn run(&self, request: &LoreRequest, stop: &dyn Fn() -> bool) -> Result<LoreOutcome> {
        self.follow(request, stop, &|_| {})
    }

    pub fn follow(
        &self,
        request: &LoreRequest,
        stop: &dyn Fn() -> bool,
        told: &dyn Fn(LoreProgress),
    ) -> Result<LoreOutcome> {
        let line = request.line()?;
        let mut child = self.start()?;
        let outcome = self.converse(&mut child, line, stop, told);
        let ended = end(&mut child, if outcome.is_ok() { self.grace } else { Duration::ZERO });
        let outcome = outcome?;
        ended?;
        outcome.outcome()
    }

    fn start(&self) -> Result<Child> {
        Command::new(self.program)
            .env_clear()
            .envs(environment(self.private))
            .current_dir(self.private)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                let detail = format!("{}: {error}", self.program.display());
                refused(LoreRefusal::HelperUnavailable, detail)
            })
    }

    fn converse(
        &self,
        child: &mut Child,
        line: Vec<u8>,
        stop: &dyn Fn() -> bool,
        told: &dyn Fn(LoreProgress),
    ) -> Result<LoreReply> {
        let pipes = child.stdin.take().zip(child.stdout.take()).zip(child.stderr.take());
        let Some(((mut input, output), complaints)) = pipes else {
            return Err(refused(LoreRefusal::HelperUnavailable, "the helper has no pipes"));
        };
        let replies = listen(output, complaints);
        let (sent, sending) = mpsc::channel();
        std::thread::spawn(move || {
            let outcome = send(&mut input, &line);
            drop(sent.send(outcome.map(|()| input)));
        });
        let started = Instant::now();
        let (mut heard, mut counted) = (started, (0, 0));
        let mut asked_to_stop: Option<Instant> = None;
        let mut input = None;
        loop {
            match replies.recv_timeout(POLL_INTERVAL) {
                Ok(Ok(LoreReply::Working(progress))) => {
                    let counts = (progress.done, progress.steps);
                    if counts != counted {
                        heard = Instant::now();
                    }
                    counted = counts;
                    told(progress);
                }
                Ok(reply) => return reply,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(refused(LoreRefusal::Stopped, "the helper's answer was lost"));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if let Some(written) = sending.try_iter().next() {
                input = Some(written?);
            }
            let is_late = heard.elapsed() >= self.deadline || started.elapsed() >= self.limit;
            match asked_to_stop {
                None if stop() || is_late => {
                    asked_to_stop = Some(Instant::now());
                }
                Some(asked) if asked.elapsed() >= self.grace => {
                    return Err(refused(LoreRefusal::Stopped, "the helper did not end in time"));
                }
                _ => {}
            }
            if asked_to_stop.is_some() {
                drop(input.take());
            }
        }
    }
}

fn failed(error: std::io::Error) -> Error {
    refused(LoreRefusal::Failed, error.to_string())
}

fn send(input: &mut ChildStdin, line: &[u8]) -> Result<()> {
    match input.write_all(line).and_then(|()| input.flush()) {
        Err(error) if error.kind() != ErrorKind::BrokenPipe => Err(failed(error)),
        _ => Ok(()),
    }
}

fn listen(output: ChildStdout, complaints: ChildStderr) -> Receiver<Result<LoreReply>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let complaint = std::thread::spawn(move || complaint(complaints));
        let mut output = BufReader::new(output);
        let reply = loop {
            match next(&mut output) {
                Ok(Some(reply @ LoreReply::Working(_))) => {
                    if sender.send(Ok(reply)).is_err() {
                        return;
                    }
                }
                reply => break reply,
            }
        };
        let reply = reply.and_then(|reply| {
            if let Some(reply) = reply {
                return Ok(reply);
            }
            let said = complaint.join().map_err(|_| {
                refused(LoreRefusal::Failed, "the helper's messages could not be read")
            })??;
            Err(refused(
                LoreRefusal::Stopped,
                format!("the helper ended without an answer: {said}"),
            ))
        });
        drop(sender.send(reply));
    });
    receiver
}

fn next(output: &mut impl BufRead) -> Result<Option<LoreReply>> {
    let mut line = Vec::new();
    output.take(MAX_REPLY_BYTES as u64).read_until(LINE_END, &mut line).map_err(failed)?;
    if line.len() == MAX_REPLY_BYTES {
        return Err(refused(LoreRefusal::TooLarge, "the helper answered too much"));
    }
    if line.is_empty() {
        return Ok(None);
    }
    decode(&line).map(Some).map_err(|error| {
        refused(LoreRefusal::Stopped, format!("the helper's answer broke off: {error}"))
    })
}

fn read(from: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    from.take(limit as u64).read_to_end(&mut bytes).map_err(failed)?;
    Ok(bytes)
}

fn complaint(mut from: ChildStderr) -> Result<String> {
    let said = read(from.by_ref(), MAX_COMPLAINT_BYTES)?;
    std::io::copy(&mut from, &mut std::io::sink()).map_err(failed)?;
    Ok(String::from_utf8_lossy(&said).trim().to_owned())
}

fn end(child: &mut Child, grace: Duration) -> Result<()> {
    let started = Instant::now();
    while child.try_wait().map_err(failed)?.is_none() {
        if started.elapsed() >= grace {
            child.kill().map_err(failed)?;
            child.wait().map_err(failed)?;
            break;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    Ok(())
}
