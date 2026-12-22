use super::*;

pub(super) fn guest_serial_artifact(
    slot: &OutputSlot,
    handle: &RunHandle,
    run_id: AgentRunId,
) -> Result<Option<AgentArtifactWriteInput>> {
    let Some(bytes) = handle.console_tail()? else {
        return Ok(None);
    };
    validate_guest_serial_tail(run_id, &bytes)?;
    Ok(Some(AgentArtifactWriteInput {
        kind: slot.serial_artifact_kind.clone(),
        bytes,
        created_at_ms: now_ms()?,
    }))
}

pub fn validate_guest_serial_tail(run_id: AgentRunId, bytes: &[u8]) -> Result<()> {
    if bytes.len() > agents::microvm::backend::CONSOLE_TAIL_BYTES {
        return Err(output_invalid(run_id, AgentRunOutputInvalidCause::GuestSerialTailTooLarge));
    }
    Ok(())
}

pub(super) fn bounded_cli_diagnostic(text: &str) -> Option<CliExitDiagnostic> {
    let mut bounded = String::new();
    let safe =
        text.trim().split('\n').map(redact_tool_text_credentials).collect::<Vec<_>>().join("\n");
    for character in safe.chars() {
        if character.is_control() {
            continue;
        }
        if bounded.len() + character.len_utf8() > MAX_CLI_EXIT_DIAGNOSTIC_BYTES {
            break;
        }
        bounded.push(character);
    }
    if bounded.is_empty() {
        return None;
    }
    CliExitDiagnostic::try_from(bounded).ok()
}

pub(super) fn bounded_cli_stderr_tail(bytes: &[u8]) -> Result<Option<CliStderrTail>> {
    let text: String = String::from_utf8_lossy(bytes)
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
        .collect();
    let safe = text.lines().map(redact_tool_text_credentials).collect::<Vec<_>>().join("\n");
    let mut start = safe.len().saturating_sub(MAX_CLI_STDERR_TAIL_BYTES);
    while !safe.is_char_boundary(start) {
        start += 1;
    }
    let tail = &safe[start..];
    if tail.trim().is_empty() {
        return Ok(None);
    }
    CliStderrTail::try_from(tail.to_owned()).map(Some)
}

#[cfg(feature = "test-support")]
pub fn bounded_cli_stderr_tail_for_test(bytes: &[u8]) -> Result<Option<CliStderrTail>> {
    bounded_cli_stderr_tail(bytes)
}

pub(super) fn last_turn_failed_message(output: &str) -> Option<CliExitDiagnostic> {
    let mut last = None;
    for line in output.lines() {
        if !line.trim_start().starts_with('{') || !line.contains(TURN_FAILED_EVENT_MARKER) {
            continue;
        }
        let Some(record) = serde_json::from_str::<serde_json::Value>(line).ok() else {
            continue;
        };
        if record.get(CLI_EVENT_TYPE_FIELD).and_then(serde_json::Value::as_str)
            == Some(TURN_FAILED_EVENT_TYPE)
        {
            let message = record
                .pointer(CLI_EVENT_ERROR_MESSAGE_POINTER)
                .or_else(|| record.get(CLI_EVENT_MESSAGE_FIELD))
                .and_then(serde_json::Value::as_str);
            if let Some(message) = message {
                last = bounded_cli_diagnostic(message);
            }
        }
    }
    last
}

pub(super) async fn failure_artifacts(
    slot: &OutputSlot,
    handle: &RunHandle,
    run_id: AgentRunId,
    persisted_digests: &HashMap<String, String>,
) -> Result<Option<(PathBuf, Vec<AgentArtifactWriteInput>)>> {
    let Some(root) = &slot.artifact_root else {
        return Ok(None);
    };
    let mut artifacts = Vec::new();
    if let Some(bytes) = slot.failure_output.lock().await.clone() {
        push_changed_failure_artifact(
            &mut artifacts,
            persisted_digests,
            AgentArtifactWriteInput {
                kind: slot.artifact_kind.clone(),
                bytes,
                created_at_ms: now_ms()?,
            },
        );
    }
    let stderr = slot.stderr_tail.lock().await.clone();
    if !stderr.is_empty() {
        let output = bounded_failed_output(run_id, &[], &stderr, 0, true, false, false)?;
        push_changed_failure_artifact(
            &mut artifacts,
            persisted_digests,
            AgentArtifactWriteInput {
                kind: slot.stderr_artifact_kind.clone(),
                bytes: output.text().as_str().as_bytes().to_vec(),
                created_at_ms: now_ms()?,
            },
        );
    }
    if let Some(cause) = slot.transport_cause.lock().await.clone() {
        let output = bounded_failed_output(run_id, &[], &cause, 0, true, false, false)?;
        push_changed_failure_artifact(
            &mut artifacts,
            persisted_digests,
            AgentArtifactWriteInput {
                kind: slot.transport_artifact_kind.clone(),
                bytes: output.text().as_str().as_bytes().to_vec(),
                created_at_ms: now_ms()?,
            },
        );
    }
    if let Some(cause) = slot.output_cause.lock().await.clone() {
        let output = bounded_failed_output(run_id, &[], &cause, 0, true, false, false)?;
        push_changed_failure_artifact(
            &mut artifacts,
            persisted_digests,
            AgentArtifactWriteInput {
                kind: slot.output_cause_artifact_kind.clone(),
                bytes: output.text().as_str().as_bytes().to_vec(),
                created_at_ms: now_ms()?,
            },
        );
    }
    if let Some(serial) = guest_serial_artifact(slot, handle, run_id)? {
        push_changed_failure_artifact(&mut artifacts, persisted_digests, serial);
    }
    if artifacts.is_empty() {
        return Ok(None);
    }
    Ok(Some((root.clone(), artifacts)))
}

pub(super) async fn validated_failure_artifacts(
    slot: &OutputSlot,
    handle: &RunHandle,
    run_id: AgentRunId,
    persisted_digests: &HashMap<String, String>,
    failure: RunFailure,
) -> Result<(RunFailure, Option<(PathBuf, Vec<AgentArtifactWriteInput>)>)> {
    match failure_artifacts(slot, handle, run_id, persisted_digests).await {
        Ok(artifacts) => Ok((failure, artifacts)),
        Err(Error::AgentRun { reason: AgentRunError::OutputInvalid { cause, .. } }) => {
            let failure = match failure {
                existing @ (RunFailure::OutputInvalid { .. }
                | RunFailure::RunnerHostRejected { .. }
                | RunFailure::ModelAccountRefused { .. }) => existing,
                _ => RunFailure::OutputInvalid { cause },
            };
            Ok((failure, None))
        }
        Err(error) => Err(error),
    }
}

pub(super) fn push_changed_failure_artifact(
    artifacts: &mut Vec<AgentArtifactWriteInput>,
    persisted_digests: &HashMap<String, String>,
    mut artifact: AgentArtifactWriteInput,
) {
    if let Some(digest) = persisted_digests.get(&artifact.kind) {
        if format!("{:x}", Sha256::digest(&artifact.bytes)) == *digest {
            return;
        }
        artifact.kind.push_str(FINAL_TAIL_ARTIFACT_SUFFIX);
    }
    artifacts.push(artifact);
}

pub(super) async fn retained_output_artifacts(
    history: &AgentHistoryService,
    run_id: AgentRunId,
    kinds: &[String],
) -> Result<Vec<Option<AgentArtifact>>> {
    let mut candidates = vec![(None, None); kinds.len()];
    let mut cursor = None;
    loop {
        let detail = history.detail(run_id, None, cursor, AGENT_RUN_PAGE_LIMIT).await?;
        for artifact in detail.artifacts {
            let final_kind = artifact.kind.strip_suffix(FINAL_TAIL_ARTIFACT_SUFFIX);
            let kind = final_kind.map_or(artifact.kind.as_str(), |kind| kind);
            if let Some(index) = kinds.iter().position(|candidate| candidate == kind) {
                let candidate = if final_kind.is_some() {
                    &mut candidates[index].1
                } else {
                    &mut candidates[index].0
                };
                if candidate.replace(artifact).is_some() {
                    return Err(persistence());
                }
            }
        }
        match detail.next_artifact_id {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(candidates.into_iter().map(|(initial, final_tail)| final_tail.or(initial)).collect())
}
