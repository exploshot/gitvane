use super::*;

pub(super) type OutputCheck = std::result::Result<(), AgentRunOutputInvalidCause>;

pub(super) fn append_output_tail(
    run_id: AgentRunId,
    tail: &mut Vec<u8>,
    bytes: &[u8],
    dropped: &mut u64,
    partial_line: &mut ToolTextCredentialPrefix,
) -> Result<()> {
    tail.extend_from_slice(bytes);
    if tail.len() > MAX_AGENT_RUN_TEXT_BYTES {
        let excess = tail.len() - MAX_AGENT_RUN_TEXT_BYTES;
        partial_line.observe(&tail[..excess]);
        tail.drain(..excess);
        let excess = u64::try_from(excess)
            .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))?;
        *dropped = dropped
            .checked_add(excess)
            .ok_or_else(|| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))?;
    }
    Ok(())
}

pub(super) fn aligned_cli_tail(tail: &[u8], partial_line: bool) -> (&[u8], u64) {
    if !partial_line {
        return (tail, 0);
    }
    match tail.iter().position(|byte| *byte == b'\n') {
        Some(position) => (&tail[position + 1..], (position + 1) as u64),
        None => (tail, 0),
    }
}

pub(super) fn lossy_source_offset(source: &[u8], decoded_offset: usize) -> usize {
    let mut decoded = 0;
    let mut offset = 0;
    for chunk in source.utf8_chunks() {
        if decoded_offset <= decoded + chunk.valid().len() {
            return offset + decoded_offset - decoded;
        }
        decoded += chunk.valid().len();
        offset += chunk.valid().len();
        if !chunk.invalid().is_empty() {
            decoded += char::REPLACEMENT_CHARACTER.len_utf8();
            offset += chunk.invalid().len();
        }
    }
    offset
}

pub(super) fn sanitized_character(character: char) -> char {
    if character.is_control() && !matches!(character, '\n' | '\t') { ' ' } else { character }
}

pub(super) fn retained_source_start(
    run_id: AgentRunId,
    source: &[u8],
    budget: usize,
) -> Result<usize> {
    let mut boundaries = Vec::new();
    let mut source_offset = 0;
    let mut encoded_len = 0;
    for chunk in source.utf8_chunks() {
        for character in chunk.valid().chars() {
            source_offset += character.len_utf8();
            encoded_len += sanitized_character(character).len_utf8();
            boundaries.push((source_offset, encoded_len));
        }
        if !chunk.invalid().is_empty() {
            source_offset += chunk.invalid().len();
            encoded_len += char::REPLACEMENT_CHARACTER.len_utf8();
            boundaries.push((source_offset, encoded_len));
        }
    }
    if source.len() <= budget && encoded_len <= budget {
        return Ok(0);
    }
    boundaries
        .into_iter()
        .find(|(offset, encoded)| {
            source.len() - offset <= budget && encoded_len - encoded <= budget
        })
        .map(|(offset, _)| offset)
        .ok_or_else(|| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))
}

pub(super) struct FailedOutputLine {
    pub(super) text: String,
    pub(super) retained_source_len: usize,
    pub(super) replaced_control_characters: u64,
    pub(super) exhausted: bool,
}

pub(super) fn failed_output_line(
    run_id: AgentRunId,
    source: &[u8],
    budget: usize,
    sensitive: bool,
    remove_usage: bool,
) -> Result<FailedOutputLine> {
    let newline = source.ends_with(b"\n");
    let record = if newline { &source[..source.len() - 1] } else { source };
    let redaction = redact_output_record(record, remove_usage);
    let (rewritten, cut) = if sensitive {
        (None, Some(0))
    } else {
        match redaction {
            RedactedOutputRecord::Json { text, redacted } => (redacted.then_some(text), None),
            RedactedOutputRecord::Text { cut, .. } => (None, cut),
        }
    };
    let rewritten = rewritten.filter(|text| text.as_bytes() != record);
    let record = match &rewritten {
        Some(text) => text.as_bytes(),
        None => record,
    };
    let marker_len = if cut.is_some() { TOOL_TEXT_REDACTION.len() } else { 0 };
    let reserved = marker_len + usize::from(newline);
    if reserved > budget {
        return Ok(FailedOutputLine {
            text: String::new(),
            retained_source_len: 0,
            replaced_control_characters: 0,
            exhausted: true,
        });
    }
    let prefix_end = cut.map_or(record.len(), |cut| lossy_source_offset(record, cut));
    let prefix = &record[..prefix_end];
    let start = retained_source_start(run_id, prefix, budget - reserved)?;
    let retained = &prefix[start..];
    let mut replaced_control_characters = 0;
    let mut text: String = String::from_utf8_lossy(retained)
        .chars()
        .map(|character| {
            let sanitized = sanitized_character(character);
            replaced_control_characters += u64::from(sanitized != character);
            sanitized
        })
        .collect();
    if cut.is_some() {
        text.push_str(TOOL_TEXT_REDACTION);
    }
    let mut retained_source_len = if rewritten.is_some() { 0 } else { retained.len() };
    if newline {
        text.push('\n');
        retained_source_len += 1;
    }
    if !text.trim().is_empty() && BoundedText::new(text.clone()).is_err() {
        text = TOOL_TEXT_REDACTION.to_owned();
        retained_source_len = 0;
        if text.len() > budget {
            text.clear();
        }
    }
    if text.as_bytes() == source {
        retained_source_len = source.len();
    }
    Ok(FailedOutputLine {
        text,
        retained_source_len,
        replaced_control_characters,
        exhausted: start > 0,
    })
}

pub(super) fn bounded_failed_output(
    run_id: AgentRunId,
    stdout: &[u8],
    stderr: &[u8],
    dropped: u64,
    strict_cli_records: bool,
    stdout_sensitive: bool,
    stderr_sensitive: bool,
) -> Result<AgentRunOutput> {
    if stdout.is_empty() && stderr.is_empty() && dropped == 0 {
        return Err(run_error(AgentRunError::NoOutput { run_id: run_id.to_hex() }));
    }
    let source_len = dropped
        .checked_add(stdout.len() as u64)
        .and_then(|count| count.checked_add(stderr.len() as u64))
        .ok_or_else(|| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))?;
    let mut lines = Vec::new();
    let mut budget = MAX_AGENT_RUN_TEXT_BYTES;
    let mut retained_source_len = 0_u64;
    let mut replaced_control_characters = 0_u64;
    for (source, sensitive, remove_usage) in
        [(stderr, stderr_sensitive, false), (stdout, stdout_sensitive, true)]
    {
        let records: Vec<_> = source.split_inclusive(|byte| *byte == b'\n').collect();
        for (index, record) in records.into_iter().enumerate().rev() {
            if budget == 0 {
                break;
            }
            let line = failed_output_line(
                run_id,
                record,
                budget,
                sensitive && index == 0,
                strict_cli_records && remove_usage,
            )?;
            if line.text.is_empty() && !record.is_empty() {
                budget = 0;
                break;
            }
            budget = if line.exhausted { 0 } else { budget - line.text.len() };
            retained_source_len += line.retained_source_len as u64;
            replaced_control_characters += line.replaced_control_characters;
            lines.push(line.text);
        }
    }
    let mut text = lines.into_iter().rev().collect::<String>();
    if source_len > 0 && text.trim().is_empty() {
        text = TOOL_TEXT_REDACTION.to_owned();
        retained_source_len = 0;
    }
    if BoundedText::new(text.clone()).is_err() {
        text = TOOL_TEXT_REDACTION.to_owned();
        retained_source_len = 0;
    }
    let dropped = source_len
        .checked_sub(retained_source_len)
        .ok_or_else(|| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))?;
    let text = BoundedText::new(text)
        .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::BoundedTextRejected))?;
    let mut output = AgentRunOutput::new(text, Vec::new(), RunTerminal::Failed)?;
    if dropped > 0 || replaced_control_characters > 0 {
        output = output.with_truncation(AgentRunOutputTruncation {
            dropped_bytes: dropped,
            replaced_control_characters,
        });
    }
    Ok(output)
}

pub(super) fn output_invalid(run_id: AgentRunId, cause: AgentRunOutputInvalidCause) -> Error {
    run_error(AgentRunError::OutputInvalid { run_id: run_id.to_hex(), cause: Box::new(cause) })
}

pub(super) fn observe_cause(observed: &mut Option<AgentRunOutputInvalidCause>, check: OutputCheck) {
    if observed.is_none() {
        *observed = check.err();
    }
}

pub(super) fn ends_run(cause: &AgentRunOutputInvalidCause) -> bool {
    matches!(
        cause,
        AgentRunOutputInvalidCause::CliRecordRejected {
            rejection: AgentToolingRejection::StreamRejected {
                cause: AgentStreamRejection::BuiltInTool
            },
            ..
        }
    )
}

pub(super) fn recoverable_output_cause(cause: &AgentRunOutputInvalidCause) -> bool {
    !ends_run(cause)
        && matches!(
            cause,
            AgentRunOutputInvalidCause::TextBudget
                | AgentRunOutputInvalidCause::StderrBudget
                | AgentRunOutputInvalidCause::StdoutNotUtf8
                | AgentRunOutputInvalidCause::StderrNotUtf8
                | AgentRunOutputInvalidCause::CliRecordMalformed
                | AgentRunOutputInvalidCause::CliRecordRejected { .. }
                | AgentRunOutputInvalidCause::CliRecordTooLarge
                | AgentRunOutputInvalidCause::CliEventUnknown { .. }
        )
}

pub(super) fn observe_control_cause(
    observed: &mut Option<AgentRunOutputInvalidCause>,
    cause: AgentRunOutputInvalidCause,
) {
    if observed.as_ref().is_none_or(recoverable_output_cause) {
        *observed = Some(cause);
    }
}

pub(super) fn append_within_text_budget(
    stdout: &mut Vec<u8>,
    reserved: usize,
    bytes: &[u8],
) -> OutputCheck {
    let length =
        stdout.len().checked_add(reserved).and_then(|length| length.checked_add(bytes.len()));
    if !length.is_some_and(|length| length <= MAX_AGENT_RUN_TEXT_BYTES) {
        return Err(AgentRunOutputInvalidCause::TextBudget);
    }
    stdout.extend_from_slice(bytes);
    Ok(())
}

pub(super) fn cli_record_cause(error: &Error, record: &[u8]) -> AgentRunOutputInvalidCause {
    if let Some(cause) = agents::unknown_cli_event_cause(error, record) {
        return cause;
    }
    if !serde_json::from_slice::<serde_json::Value>(record).is_ok_and(|value| {
        ["type", "event"]
            .iter()
            .any(|name| value.get(name).and_then(serde_json::Value::as_str).is_some())
    }) {
        return AgentRunOutputInvalidCause::CliRecordMalformed;
    }
    if let Error::AgentTooling { reason } = error {
        let tool = matches!(
            reason,
            AgentToolingRejection::StreamRejected { cause: AgentStreamRejection::BuiltInTool }
        )
        .then(|| agents::cli_record_tool_name(record))
        .flatten();
        return AgentRunOutputInvalidCause::CliRecordRejected { rejection: *reason, tool };
    }
    AgentRunOutputInvalidCause::CliRecordMalformed
}

pub(super) fn push_cli_record(
    sequence: &mut agents::CliRecordSequence,
    record: &[u8],
) -> std::result::Result<agents::CliRecordRetention, AgentRunOutputInvalidCause> {
    std::str::from_utf8(record).map_err(|_| AgentRunOutputInvalidCause::StdoutNotUtf8)?;
    sequence.push(record).map_err(|error| cli_record_cause(&error, record))
}

pub(super) fn retain_cli_record(
    stdout: &mut Vec<u8>,
    final_message: &mut Option<std::ops::Range<usize>>,
    sequence: &mut agents::CliRecordSequence,
    reserved: usize,
    record: &[u8],
) -> OutputCheck {
    let line = record.trim_ascii();
    if line.is_empty() {
        return Ok(());
    }
    match push_cli_record(sequence, line)? {
        agents::CliRecordRetention::Discardable => Ok(()),
        agents::CliRecordRetention::Required => append_within_text_budget(stdout, reserved, record),
        agents::CliRecordRetention::FinalMessage => {
            if let Some(superseded) = final_message.take() {
                stdout.drain(superseded);
            }
            let start = stdout.len();
            append_within_text_budget(stdout, reserved, record)?;
            *final_message = Some(start..stdout.len());
            Ok(())
        }
    }
}

pub(super) struct CliRecordBuffer {
    pub(super) pending: Vec<u8>,
    pub(super) final_message: Option<std::ops::Range<usize>>,
    pub(super) sequence: agents::CliRecordSequence,
    pub(super) compacted: bool,
    pub(super) failure: Option<AgentRunOutputInvalidCause>,
}

impl CliRecordBuffer {
    pub(super) fn new(file_tools: agents::CliFileTools) -> Self {
        Self {
            pending: Vec::new(),
            final_message: None,
            sequence: agents::CliRecordSequence::with_file_tools(file_tools),
            compacted: false,
            failure: None,
        }
    }

    pub(super) fn push(
        &mut self,
        stdout: &mut Vec<u8>,
        reserved: usize,
        chunk: &[u8],
    ) -> OutputCheck {
        if let Some(failure) = &self.failure {
            return Err(failure.clone());
        }
        let result = self.push_inner(stdout, reserved, chunk);
        if let Err(failure) = &result {
            self.pending.clear();
            self.failure = Some(failure.clone());
        }
        result
    }

    pub(super) fn compact(&mut self, stdout: &mut Vec<u8>, reserved: usize) -> OutputCheck {
        if !self.compacted {
            self.compacted = true;
            self.pending = std::mem::take(stdout);
            self.sequence.restart();
        }
        self.push(stdout, reserved, &[])
    }

    pub(super) fn push_inner(
        &mut self,
        stdout: &mut Vec<u8>,
        reserved: usize,
        chunk: &[u8],
    ) -> OutputCheck {
        if !self.compacted {
            if append_within_text_budget(stdout, reserved, chunk).is_ok() {
                self.pending.extend_from_slice(chunk);
                let mut consumed = 0;
                while let Some(end) =
                    self.pending[consumed..].iter().position(|byte| *byte == b'\n')
                {
                    if end > agents::MAX_CLI_STREAM_EVENT_BYTES {
                        return Err(AgentRunOutputInvalidCause::CliRecordTooLarge);
                    }
                    let next = consumed + end + 1;
                    let line = self.pending[consumed..next].trim_ascii();
                    if !line.is_empty() {
                        push_cli_record(&mut self.sequence, line)?;
                    }
                    consumed = next;
                }
                self.pending.drain(..consumed);
                return Ok(());
            }
            self.compacted = true;
            self.pending = std::mem::take(stdout);
            self.sequence.restart();
        }
        self.pending.extend_from_slice(chunk);
        let mut consumed = 0;
        while let Some(end) = self.pending[consumed..].iter().position(|byte| *byte == b'\n') {
            if end > agents::MAX_CLI_STREAM_EVENT_BYTES {
                return Err(AgentRunOutputInvalidCause::CliRecordTooLarge);
            }
            let next = consumed + end + 1;
            retain_cli_record(
                stdout,
                &mut self.final_message,
                &mut self.sequence,
                reserved,
                &self.pending[consumed..next],
            )?;
            consumed = next;
        }
        self.pending.drain(..consumed);
        if self.pending.len() > agents::MAX_CLI_STREAM_EVENT_BYTES {
            return Err(AgentRunOutputInvalidCause::CliRecordTooLarge);
        }
        Ok(())
    }

    pub(super) fn finish(
        &mut self,
        stdout: &mut Vec<u8>,
        reserved: usize,
        interrupted: bool,
    ) -> OutputCheck {
        if let Some(failure) = &self.failure {
            return Err(failure.clone());
        }
        let record = std::mem::take(&mut self.pending);
        if record.is_empty() {
            return Ok(());
        }
        if !self.compacted {
            if !interrupted {
                let line = record.trim_ascii();
                if !line.is_empty() {
                    push_cli_record(&mut self.sequence, line)?;
                }
            }
            return Ok(());
        }
        if interrupted {
            return append_within_text_budget(stdout, reserved, &record);
        }
        retain_cli_record(stdout, &mut self.final_message, &mut self.sequence, reserved, &record)
    }
}

pub(super) enum RedactedOutputRecord {
    Json { text: String, redacted: bool },
    Text { cut: Option<usize>, malformed_json: bool },
}

pub(super) fn redact_json_output(value: &mut serde_json::Value, remove_usage: bool) {
    match value {
        serde_json::Value::Object(object) => {
            object.retain(|key, _| {
                !is_cli_session_key(key)
                    && !(remove_usage && key.eq_ignore_ascii_case(CLI_USAGE_FIELD))
            });
            for (key, value) in object {
                if is_tool_credential_key(key) {
                    *value = serde_json::Value::String(TOOL_TEXT_REDACTION.to_owned());
                } else {
                    redact_json_output(value, remove_usage);
                }
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                redact_json_output(value, remove_usage);
            }
        }
        serde_json::Value::String(text) => {
            *text =
                text.split('\n').map(redact_tool_text_credentials).collect::<Vec<_>>().join("\n");
        }
        _ => {}
    }
}

pub(super) fn redact_output_record(record: &[u8], remove_usage: bool) -> RedactedOutputRecord {
    match serde_json::from_slice::<serde_json::Value>(record) {
        Ok(mut value) => {
            value.sort_all_objects();
            let original = value.to_string();
            redact_json_output(&mut value, remove_usage);
            let text = value.to_string();
            let redacted = text != original
                || record.contains(&b'\\')
                || tool_text_credential_cut(&String::from_utf8_lossy(record)).is_some();
            RedactedOutputRecord::Json { text, redacted }
        }
        Err(_) => {
            let text = String::from_utf8_lossy(record);
            let malformed_json = text.trim_start().starts_with(['{', '[', '"']);
            let cut = tool_text_credential_cut(&text);
            RedactedOutputRecord::Text {
                cut: if malformed_json { Some(0) } else { cut },
                malformed_json,
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum PlainTextLines {
    Reject,
    Redact,
    PassThrough,
}

pub(super) fn redact_cli_metadata(
    run_id: AgentRunId,
    text: &str,
    remove_usage: bool,
    plain_text: PlainTextLines,
) -> Result<String> {
    let mut redacted = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let record = line.trim_end_matches('\n');
        match redact_output_record(record.as_bytes(), remove_usage) {
            RedactedOutputRecord::Json { text, redacted: true } => redacted.push_str(&text),
            RedactedOutputRecord::Json { redacted: false, .. } => redacted.push_str(record),
            RedactedOutputRecord::Text { malformed_json: true, .. } => {
                return Err(output_invalid(
                    run_id,
                    AgentRunOutputInvalidCause::SessionRedactionFailed,
                ));
            }
            RedactedOutputRecord::Text { cut: Some(cut), .. } => {
                if matches!(plain_text, PlainTextLines::PassThrough | PlainTextLines::Reject) {
                    return Err(output_invalid(
                        run_id,
                        AgentRunOutputInvalidCause::BoundedTextRejected,
                    ));
                }
                redacted.push_str(&record[..cut]);
                redacted.push_str(TOOL_TEXT_REDACTION);
            }
            RedactedOutputRecord::Text { cut: None, .. } => {
                if matches!(plain_text, PlainTextLines::Reject) {
                    return Err(output_invalid(
                        run_id,
                        AgentRunOutputInvalidCause::SessionRedactionFailed,
                    ));
                }
                redacted.push_str(record);
            }
        }
        if line.ends_with('\n') {
            redacted.push('\n');
        }
    }
    Ok(redacted)
}

pub async fn validate_runner_output_with_limit(
    run_id: AgentRunId,
    stream: &mut RunnerOutputStream,
    observe_cli_limits: bool,
    strict_cli_records: bool,
    egress: Option<Arc<SqlStore>>,
) -> Result<(Result<AgentRunOutput>, Option<LimitSignal>, Option<LimitSignal>, Option<Vec<u8>>)> {
    validate_runner_output_until_stop(
        run_id,
        stream,
        observe_cli_limits,
        strict_cli_records,
        egress,
        OutputStopSignals {
            stop: None,
            await_on_interruption: false,
            pending_inbox_failure: None,
            handle: None,
        },
        OutputCapture {
            stderr_tail: None,
            diagnostic_signal: None,
            live_log: None,
            account_refusal: None,
            file_tools: agents::CliFileTools::Denied,
            isolation: IsolationClass::MicroVm,
        },
    )
    .await
}

pub(super) struct OutputStopSignals<'a> {
    pub(super) stop: Option<(&'a AtomicBool, &'a Notify)>,
    pub(super) await_on_interruption: bool,
    pub(super) pending_inbox_failure: Option<&'a AtomicBool>,
    pub(super) handle: Option<&'a RunHandle>,
}

pub(super) struct OutputCapture<'a> {
    pub(super) stderr_tail: Option<&'a AsyncMutex<Vec<u8>>>,
    pub(super) diagnostic_signal: Option<&'a McpHostExitSignal>,
    pub(super) live_log: Option<&'a LiveLog>,
    pub(super) account_refusal: Option<(&'a str, &'a AsyncMutex<Option<ModelKeyRefusal>>)>,
    pub(super) file_tools: agents::CliFileTools,
    pub(super) isolation: IsolationClass,
}

impl OutputCapture<'_> {
    fn log(&self, stream: LogStream, bytes: &[u8]) {
        if let Some(log) = self.live_log
            && let Err(error) = log.push(stream, bytes)
        {
            eprintln!("agent run live log incomplete: {error}");
        }
    }
}

pub(super) async fn validate_runner_output_until_stop(
    run_id: AgentRunId,
    stream: &mut RunnerOutputStream,
    observe_cli_limits: bool,
    strict_cli_records: bool,
    egress: Option<Arc<SqlStore>>,
    stop_signals: OutputStopSignals<'_>,
    capture: OutputCapture<'_>,
) -> Result<(Result<AgentRunOutput>, Option<LimitSignal>, Option<LimitSignal>, Option<Vec<u8>>)> {
    let OutputStopSignals {
        stop: stop_output,
        await_on_interruption: await_stop_on_interruption,
        pending_inbox_failure: pending_inbox_failure_stop,
        handle,
    } = stop_signals;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut stdout_tail = Vec::new();
    let mut stderr_tail = Vec::new();
    let mut stdout_tail_dropped = 0_u64;
    let mut stderr_tail_dropped = 0_u64;
    let mut stdout_partial_line = ToolTextCredentialPrefix::default();
    let mut stderr_partial_line = ToolTextCredentialPrefix::default();
    let mut cli_records = CliRecordBuffer::new(capture.file_tools);
    let mut invalid: Option<AgentRunOutputInvalidCause> = None;
    let mut diagnostic_lines = Vec::new();
    let mut interrupted = false;
    let mut output_cut_off = false;
    let terminal = loop {
        let next = if let Some((stop_flag, stop_notify)) = stop_output {
            let stopped = stop_notify.notified();
            tokio::pin!(stopped);
            stopped.as_mut().enable();
            tokio::select! {
                biased;
                result = stream.recv() => Some(result),
                _ = async {
                    if !stop_flag.load(Ordering::Acquire) {
                        stopped.await;
                    }
                } => None,
            }
        } else {
            Some(stream.recv().await)
        };
        let frame = match next {
            None => {
                if let Some(cause) =
                    invalid.as_ref().filter(|cause| !recoverable_output_cause(cause))
                {
                    return Err(output_invalid(run_id, cause.clone()));
                }
                if stdout_tail.is_empty() && stderr_tail.is_empty() {
                    return Err(run_error(AgentRunError::NoOutput { run_id: run_id.to_hex() }));
                }
                interrupted = true;
                break RunTerminal::Failed;
            }
            Some(Ok(Some(frame))) => frame,
            Some(Ok(None) | Err(Error::AgentRun { reason: AgentRunError::RunnerLost { .. } })) => {
                if let Some(cause) =
                    invalid.as_ref().filter(|cause| !recoverable_output_cause(cause))
                {
                    return Err(output_invalid(run_id, cause.clone()));
                }
                if (!stdout_tail.is_empty() || !stderr_tail.is_empty())
                    && output_stop_observed(stop_output, await_stop_on_interruption).await
                {
                    interrupted = true;
                    break RunTerminal::Failed;
                }
                return Err(run_error(AgentRunError::OutputTerminalMissing {
                    run_id: run_id.to_hex(),
                }));
            }
            Some(Err(error)) => {
                if let Some(cause) = invalid {
                    return Err(output_invalid(run_id, cause));
                }
                if (!stdout_tail.is_empty() || !stderr_tail.is_empty())
                    && output_stop_observed(stop_output, await_stop_on_interruption).await
                {
                    eprintln!("agent output stream interrupted after bounded text: {error}");
                    interrupted = true;
                    break RunTerminal::Failed;
                }
                return Err(error);
            }
        };
        match frame {
            RunnerOutputFrame::Stdout(chunk) => {
                capture.log(LogStream::Stdout, chunk.as_slice());
                append_output_tail(
                    run_id,
                    &mut stdout_tail,
                    chunk.as_slice(),
                    &mut stdout_tail_dropped,
                    &mut stdout_partial_line,
                )?;
                if let Some(signal) = capture.diagnostic_signal {
                    diagnostic_lines.extend_from_slice(chunk.as_slice());
                    if let Some(last_line_end) =
                        diagnostic_lines.iter().rposition(|byte| *byte == b'\n')
                    {
                        let complete: Vec<u8> = diagnostic_lines.drain(..=last_line_end).collect();
                        if let Ok(lines) = std::str::from_utf8(&complete)
                            && let Some(diagnostic) = last_turn_failed_message(lines)
                        {
                            *signal.diagnostic.lock().await = Some(diagnostic);
                            signal.diagnostic_notify.notify_waiters();
                        }
                    }
                    if diagnostic_lines.len() > MAX_AGENT_RUN_TEXT_BYTES {
                        diagnostic_lines.clear();
                    }
                }
                let retained = if strict_cli_records {
                    cli_records.push(&mut stdout, stderr.len(), chunk.as_slice())
                } else {
                    append_within_text_budget(&mut stdout, stderr.len(), chunk.as_slice())
                };
                if let Err(cause) = &retained
                    && ends_run(cause)
                    && !invalid.as_ref().is_some_and(ends_run)
                {
                    observe_control_cause(&mut invalid, cause.clone());
                    if let Some(handle) = handle {
                        handle.end_run();
                    }
                }
                observe_cause(&mut invalid, retained);
            }
            RunnerOutputFrame::Stderr(chunk) => {
                capture.log(LogStream::Stderr, chunk.as_slice());
                append_output_tail(
                    run_id,
                    &mut stderr_tail,
                    chunk.as_slice(),
                    &mut stderr_tail_dropped,
                    &mut stderr_partial_line,
                )?;
                if let Some(tail) = capture.stderr_tail {
                    let output = bounded_failed_output(
                        run_id,
                        &[],
                        &stderr_tail,
                        stderr_tail_dropped,
                        true,
                        false,
                        stderr_tail_dropped > 0 && stderr_partial_line.sensitive(&stderr_tail),
                    )?;
                    *tail.lock().await = output.text().as_str().as_bytes().to_vec();
                }
                if strict_cli_records
                    && stdout
                        .len()
                        .checked_add(stderr.len())
                        .and_then(|length| length.checked_add(chunk.as_slice().len()))
                        .is_none_or(|length| length > MAX_AGENT_RUN_TEXT_BYTES)
                {
                    observe_cause(&mut invalid, cli_records.compact(&mut stdout, stderr.len()));
                }
                let length = stdout
                    .len()
                    .checked_add(stderr.len())
                    .and_then(|length| length.checked_add(chunk.as_slice().len()));
                if length.is_some_and(|length| length <= MAX_AGENT_RUN_TEXT_BYTES) {
                    stderr.extend_from_slice(chunk.as_slice());
                } else {
                    observe_cause(&mut invalid, Err(AgentRunOutputInvalidCause::StderrBudget));
                }
            }
            RunnerOutputFrame::Control(RunnerControlFrame::OutputTruncated { dropped_bytes }) => {
                if let Some(AgentRunOutputInvalidCause::GuestOutputTruncated {
                    dropped_bytes: observed_bytes,
                }) = invalid.as_mut()
                {
                    *observed_bytes =
                        observed_bytes.checked_add(dropped_bytes).ok_or_else(|| {
                            output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget)
                        })?;
                } else {
                    observe_control_cause(
                        &mut invalid,
                        AgentRunOutputInvalidCause::GuestOutputTruncated { dropped_bytes },
                    );
                }
            }
            RunnerOutputFrame::Control(RunnerControlFrame::OutputCutOff) => output_cut_off = true,
            RunnerOutputFrame::Control(RunnerControlFrame::OutputFrameLimitExceeded) => {
                observe_control_cause(&mut invalid, AgentRunOutputInvalidCause::FrameLimitExceeded);
            }
            RunnerOutputFrame::Control(RunnerControlFrame::EgressDenied { host, reason }) => {
                validate_egress_denial_host(&host).map_err(|_| {
                    output_invalid(
                        run_id,
                        AgentRunOutputInvalidCause::EgressDenied {
                            host: INVALID_EGRESS_HOST.to_owned(),
                        },
                    )
                })?;
                if let Some(store) = &egress {
                    record_egress_denial(Arc::clone(store), run_id, &host, reason).await?;
                }
                if reason.decides_the_run() {
                    let host = host.as_str().to_owned();
                    let cause = if reason == EgressDenyReason::TransportFailed {
                        AgentRunOutputInvalidCause::EgressUnreachable { host }
                    } else {
                        AgentRunOutputInvalidCause::EgressDenied { host }
                    };
                    observe_control_cause(&mut invalid, cause);
                }
            }
            RunnerOutputFrame::Control(RunnerControlFrame::EgressAllowed {
                host,
                status,
                elapsed_ms,
            }) => {
                if let Some(store) = &egress {
                    record_egress_allowed(Arc::clone(store), run_id, &host, status, elapsed_ms)
                        .await?;
                }
                if let Some((model_host, refusal)) = capture.account_refusal
                    && host.as_str() == model_host
                    && let Some(status) = status
                {
                    *refusal.lock().await = agents::account_refusal_from_status(u64::from(status));
                }
            }
            RunnerOutputFrame::Terminal(status) => {
                break match status {
                    RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
                        code: SUCCESS_GUEST_EXIT_CODE,
                    })) => RunTerminal::Completed,
                    RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(_)) => RunTerminal::Failed,
                    RunnerLiveness::Fenced => {
                        if pending_inbox_failure_stop
                            .is_some_and(|pending| pending.load(Ordering::Acquire))
                            && output_stop_observed(stop_output, await_stop_on_interruption).await
                        {
                            RunTerminal::Failed
                        } else {
                            RunTerminal::Cancelled
                        }
                    }
                    RunnerLiveness::Alive | RunnerLiveness::Unknown => {
                        return Err(run_error(AgentRunError::OutputTerminalMissing {
                            run_id: run_id.to_hex(),
                        }));
                    }
                };
            }
        }
    };
    let partial_cli_metadata_sensitive = strict_cli_records
        && stdout_partial_line.has_partial_line()
        && !stdout_tail.contains(&b'\n')
        && (cli_records.pending.is_empty()
            || match redact_output_record(&cli_records.pending, true) {
                RedactedOutputRecord::Json { redacted, .. } => redacted,
                RedactedOutputRecord::Text { cut, .. } => cut.is_some(),
            });
    observe_cause(&mut invalid, cli_records.finish(&mut stdout, stderr.len(), interrupted));
    let terminal = if interrupted { RunTerminal::Failed } else { terminal };
    let invalid_utf8 =
        std::str::from_utf8(&stdout).is_err() || std::str::from_utf8(&stderr).is_err();
    if terminal == RunTerminal::Failed && invalid.as_ref().is_none_or(recoverable_output_cause) {
        let (stdout_tail, stdout_alignment) = if strict_cli_records {
            aligned_cli_tail(&stdout_tail, stdout_partial_line.has_partial_line())
        } else {
            (&stdout_tail[..], 0)
        };
        let dropped = stdout_tail_dropped
            .checked_add(stderr_tail_dropped)
            .and_then(|count| count.checked_add(stdout_alignment))
            .ok_or_else(|| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))?;
        let (observed, terminal_signal, raw) = if invalid.is_none() && !invalid_utf8 {
            match observed_cli_limit_signals(
                run_id,
                &stdout,
                observe_cli_limits && !interrupted,
                strict_cli_records,
                capture.isolation,
            ) {
                Ok((observed, terminal_signal)) => {
                    let raw = (strict_cli_records && !interrupted).then_some(stdout);
                    (observed, terminal_signal, raw)
                }
                Err(error) => {
                    eprintln!("failed CLI output has invalid limit telemetry: {error}");
                    (None, None, None)
                }
            }
        } else {
            (None, None, None)
        };
        return Ok((
            bounded_failed_output(
                run_id,
                stdout_tail,
                &stderr_tail,
                dropped,
                strict_cli_records,
                partial_cli_metadata_sensitive
                    || (stdout_alignment == 0
                        && stdout_tail_dropped > 0
                        && stdout_partial_line.sensitive(stdout_tail)),
                stderr_tail_dropped > 0 && stderr_partial_line.sensitive(&stderr_tail),
            ),
            observed,
            terminal_signal,
            raw,
        ));
    }
    if let Some(cause) = invalid {
        return Ok((Err(output_invalid(run_id, cause)), None, None, None));
    }
    let stdout = String::from_utf8(stdout)
        .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::StdoutNotUtf8))?;
    let stderr = String::from_utf8(stderr)
        .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::StderrNotUtf8))?;
    let (observed, terminal_signal) = observed_cli_limit_signals(
        run_id,
        stdout.as_bytes(),
        observe_cli_limits && !interrupted,
        strict_cli_records,
        capture.isolation,
    )?;
    let raw_cli_output = (strict_cli_records && !interrupted).then(|| stdout.as_bytes().to_vec());
    let text = if strict_cli_records {
        redact_cli_metadata(run_id, &stdout, true, PlainTextLines::Reject)?
            + &redact_cli_metadata(run_id, &stderr, false, PlainTextLines::Redact)?
    } else {
        redact_cli_metadata(run_id, &stdout, false, PlainTextLines::PassThrough)? + &stderr
    };
    let output = BoundedText::new(text)
        .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::BoundedTextRejected))
        .and_then(|text| AgentRunOutput::new(text, Vec::new(), terminal))
        .map(|output| {
            if output_cut_off {
                output.with_truncation(AgentRunOutputTruncation::default())
            } else {
                output
            }
        });

    Ok((output, observed, terminal_signal, raw_cli_output))
}

pub(super) fn observed_cli_limit_signals(
    run_id: AgentRunId,
    stdout: &[u8],
    observe_cli_limits: bool,
    strict_cli_records: bool,
    isolation: IsolationClass,
) -> Result<(Option<LimitSignal>, Option<LimitSignal>)> {
    if !observe_cli_limits {
        return Ok((None, None));
    }
    let text = std::str::from_utf8(stdout)
        .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::StdoutNotUtf8))?;
    let observed = agents::limit_signal_from_cli_output(stdout)?;
    let terminal = match text.lines().rev().find(|line| {
        let record = line.trim();
        !record.is_empty()
            && (strict_cli_records || record.starts_with('{'))
            && !agents::is_cli_notice(record.as_bytes())
    }) {
        Some(last_record) => agents::terminal_limit_signal_from_cli_output(
            last_record.as_bytes(),
            &agents::cli_clock(isolation),
        )?,
        None => None,
    };
    let terminal = terminal.map(|terminal| match &observed {
        Some(stated) if stated.reset() != ResetTime::Absent => stated.clone(),
        _ => terminal,
    });
    Ok((observed, terminal))
}

pub(super) async fn output_stop_observed(
    stop_output: Option<(&AtomicBool, &Notify)>,
    await_stop_on_interruption: bool,
) -> bool {
    let Some((stop_flag, stop_notify)) = stop_output else {
        return false;
    };
    if stop_flag.load(Ordering::Acquire) {
        return true;
    }
    if !await_stop_on_interruption {
        return false;
    }
    let notified = stop_notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if stop_flag.load(Ordering::Acquire) {
        return true;
    }
    tokio::time::timeout(INBOX_OUTPUT_SETTLEMENT_TIMEOUT, notified).await.is_ok()
        && stop_flag.load(Ordering::Acquire)
}
