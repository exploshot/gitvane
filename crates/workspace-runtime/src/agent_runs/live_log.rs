use super::*;
use serde_json::Value;
use shared_errors::TerminalError;
use shared_types::agent_history::{AgentRunLog, AgentRunLogCursor};
use std::borrow::Cow;

const LINE_BYTES: usize = 16 * 1024;
const LONG_VALUE_BYTES: usize = 2 * 1024;
const CHUNK_BYTES: usize = 32 * 1024;
const RETAINED_BYTES: usize = 256 * 1024;
const MAX_RETAINED_LOGS: usize = 32;
const TAIL_LINES: usize = 200;
const CURSOR_INVALID: &str = "agent run log cursor is past the end of the log";

pub fn output_tail_start(text: &str) -> usize {
    let earliest = text.len().saturating_sub(CHUNK_BYTES);
    let by_bytes = match earliest.checked_sub(1) {
        Some(before) => match text.as_bytes()[before..].iter().position(|byte| *byte == b'\n') {
            Some(newline) => before + newline + 1,
            None => text.len(),
        },
        None => 0,
    };
    match text[by_bytes..].rmatch_indices('\n').nth(TAIL_LINES) {
        Some((newline, _)) => by_bytes + newline + 1,
        None => by_bytes,
    }
}

fn shorten_values(value: &mut Value) {
    match value {
        Value::String(text) => text.truncate(text.floor_char_boundary(LONG_VALUE_BYTES)),
        Value::Array(items) => items.iter_mut().for_each(shorten_values),
        Value::Object(fields) => fields.values_mut().for_each(shorten_values),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

pub fn live_log_line(run_id: AgentRunId, source: &[u8]) -> Result<String> {
    let record = match serde_json::from_slice::<Value>(source) {
        Ok(mut value) if source.len() > LINE_BYTES && value.is_object() => {
            shorten_values(&mut value);
            let short = value.to_string();
            if short.len() >= LINE_BYTES {
                return Ok(format!("{TOOL_TEXT_REDACTION}\n"));
            }
            Cow::Owned(short.into_bytes())
        }
        Ok(_) | Err(_) => Cow::Borrowed(source),
    };
    let mut text = failed_output_line(run_id, &record, LINE_BYTES, false, true)?.text;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

#[derive(Clone, Copy)]
pub(super) enum LogStream {
    Stdout,
    Stderr,
}

#[derive(Default)]
struct PendingLine {
    bytes: Vec<u8>,
    oversized: bool,
}

impl PendingLine {
    fn push(&mut self, part: &[u8]) {
        if self.oversized || self.bytes.len() + part.len() > agents::MAX_CLI_STREAM_EVENT_BYTES {
            self.oversized = true;
            self.bytes.clear();
        } else {
            self.bytes.extend_from_slice(part);
        }
    }

    fn take(&mut self, run_id: AgentRunId) -> Result<String> {
        let line = std::mem::take(self);
        if line.oversized {
            return Ok(format!("{TOOL_TEXT_REDACTION}\n"));
        }
        live_log_line(run_id, &line.bytes)
    }
}

#[derive(Default)]
struct LogState {
    start: u64,
    text: String,
    stdout: PendingLine,
    stderr: PendingLine,
    finished: bool,
}

impl LogState {
    fn pending(&mut self, stream: LogStream) -> &mut PendingLine {
        match stream {
            LogStream::Stdout => &mut self.stdout,
            LogStream::Stderr => &mut self.stderr,
        }
    }

    fn settle_line(&mut self, run_id: AgentRunId, stream: LogStream) -> Result<()> {
        let line = self.pending(stream).take(run_id)?;
        self.text.push_str(&line);
        let Some(excess) = self.text.len().checked_sub(RETAINED_BYTES).filter(|excess| *excess > 0)
        else {
            return Ok(());
        };
        let cut = match self.text.as_bytes()[excess..].iter().position(|byte| *byte == b'\n') {
            Some(newline) => excess + newline + 1,
            None => self.text.len(),
        };
        self.text.drain(..cut);
        self.start += cut as u64;
        Ok(())
    }
}

pub(super) struct LiveLog {
    run_id: AgentRunId,
    attempt: RunAttempt,
    state: Mutex<LogState>,
}

impl LiveLog {
    pub(super) fn push(&self, stream: LogStream, bytes: &[u8]) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| persistence())?;
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            state.pending(stream).push(part);
            if part.ends_with(b"\n") {
                state.settle_line(self.run_id, stream)?;
            }
        }
        Ok(())
    }

    pub(super) fn finish(&self) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| persistence())?;
        state.settle_line(self.run_id, LogStream::Stdout)?;
        state.settle_line(self.run_id, LogStream::Stderr)?;
        state.finished = true;
        Ok(())
    }

    fn finished(&self) -> Result<bool> {
        Ok(self.state.lock().map_err(|_| persistence())?.finished)
    }

    fn tail(&self) -> Result<AgentRunLog> {
        let state = self.state.lock().map_err(|_| persistence())?;
        let from = output_tail_start(&state.text);
        let offset = state.start + state.text.len() as u64;
        Ok(AgentRunLog {
            text: state.text[from..].to_owned(),
            next: AgentRunLogCursor { attempt: self.attempt, offset },
            skipped_bytes: state.start + from as u64,
        })
    }

    fn read(&self, after: Option<AgentRunLogCursor>) -> Result<AgentRunLog> {
        let state = self.state.lock().map_err(|_| persistence())?;
        let requested = match after {
            Some(cursor) if cursor.attempt == self.attempt => cursor.offset,
            _ => 0,
        };
        let from = requested.max(state.start);
        let unread = usize::try_from(from - state.start)
            .ok()
            .and_then(|start| state.text.get(start..))
            .ok_or_else(|| Error::Validation { reason: CURSOR_INVALID.to_owned() })?;
        let chunk = &unread[..unread.floor_char_boundary(CHUNK_BYTES)];
        let lines = chunk.rfind('\n').map_or(chunk.len(), |end| end + 1);
        let text = chunk[..lines].to_owned();
        Ok(AgentRunLog {
            next: AgentRunLogCursor { attempt: self.attempt, offset: from + text.len() as u64 },
            skipped_bytes: from - requested,
            text,
        })
    }
}

pub enum RunWatchStep {
    Output(String),
    Waiting,
    Ended,
}

pub struct RunWatch {
    log: Arc<LiveLog>,
    after: Option<AgentRunLogCursor>,
}

impl RunWatch {
    pub fn step(&mut self) -> Result<RunWatchStep> {
        let finished = self.log.finished()?;
        let read = self.log.read(self.after)?;
        self.after = Some(read.next);
        Ok(match (read.text.is_empty(), finished) {
            (false, _) => RunWatchStep::Output(read.text),
            (true, false) => RunWatchStep::Waiting,
            (true, true) => RunWatchStep::Ended,
        })
    }
}

#[derive(Default)]
pub(super) struct LiveLogs(Mutex<VecDeque<Arc<LiveLog>>>);

impl LiveLogs {
    pub(super) fn open(&self, run_id: AgentRunId, attempt: RunAttempt) -> Result<Arc<LiveLog>> {
        let log = Arc::new(LiveLog { run_id, attempt, state: Mutex::default() });
        let mut logs = self.0.lock().map_err(|_| persistence())?;
        logs.retain(|known| known.run_id != run_id);
        logs.push_back(Arc::clone(&log));
        if logs.len() > MAX_RETAINED_LOGS
            && let Some(finished) = logs.iter().position(|known| Arc::strong_count(known) == 1)
        {
            logs.remove(finished);
        }
        Ok(log)
    }

    fn find(&self, run_id: AgentRunId) -> Result<Option<Arc<LiveLog>>> {
        let logs = self.0.lock().map_err(|_| persistence())?;
        Ok(logs.iter().find(|log| log.run_id == run_id).cloned())
    }
}

impl RunServices {
    pub async fn watch_run(&self, run_id: AgentRunId) -> Result<RunWatch> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        let log = self
            .live_logs
            .find(run_id)?
            .ok_or(Error::Terminal { reason: TerminalError::NotThisProcess })?;
        Ok(RunWatch { log, after: None })
    }

    pub fn live_log_tail(&self, run_id: AgentRunId) -> Result<Option<AgentRunLog>> {
        self.live_logs.find(run_id)?.map(|log| log.tail()).transpose()
    }

    pub fn live_log(
        &self,
        run_id: AgentRunId,
        after: Option<AgentRunLogCursor>,
    ) -> Result<Option<AgentRunLog>> {
        self.live_logs.find(run_id)?.map(|log| log.read(after)).transpose()
    }
}
