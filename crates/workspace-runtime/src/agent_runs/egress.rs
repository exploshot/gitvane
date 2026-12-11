use super::*;

pub async fn validate_runner_output(
    run_id: AgentRunId,
    stream: &mut RunnerOutputStream,
) -> Result<AgentRunOutput> {
    validate_runner_output_with_limit(run_id, stream, false, false, None)
        .await
        .and_then(|(output, _, _, _)| output)
}

pub fn validate_egress_denial_host(host: &EgressHost) -> Result<()> {
    let value = host.as_str();
    let ip = value.trim_start_matches('[').trim_end_matches(']');
    let valid_domain = value.split('.').all(|label| {
        !label.is_empty()
            && label.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && label.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
            && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    });
    if value != INVALID_EGRESS_HOST && ip.parse::<std::net::IpAddr>().is_err() && !valid_domain {
        return Err(Error::invalid_agent_run(InvalidRequestSite::EgressHostInvalid));
    }
    Ok(())
}

pub async fn record_egress_denial(
    store: Arc<SqlStore>,
    run_id: AgentRunId,
    host: &EgressHost,
    reason: EgressDenyReason,
) -> Result<()> {
    validate_egress_denial_host(host)?;
    let port = if host.as_str() == INVALID_EGRESS_HOST { None } else { Some(EGRESS_HTTPS_PORT) };
    for _ in 0..EGRESS_EVENT_TRANSITION_RETRIES {
        let current = store.get_agent_run(run_id).await?;
        if current.run.state != RunState::Running {
            return Ok(());
        }
        let now = now_ms()?.max(current.run.updated_at_ms);
        let (next, step) = apply_run_transition(&current, &RunTransition::EgressDenied, now)?;
        match store
            .record_agent_egress_denial(
                run_id,
                current.run.revision,
                next,
                step,
                AgentEgressDenialRecordInput {
                    host: host.as_str().to_owned(),
                    port,
                    reason,
                    seen_at_ms: now,
                },
            )
            .await
        {
            Ok(()) => return Ok(()),
            Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }) => {}
            Err(error) => return Err(error),
        }
    }
    Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }))
}

pub async fn record_egress_allowed(
    store: Arc<SqlStore>,
    run_id: AgentRunId,
    host: &EgressHost,
    status: u16,
    elapsed_ms: u64,
) -> Result<()> {
    validate_egress_denial_host(host)?;
    store
        .record_agent_egress_allowed(
            run_id,
            AgentEgressAllowedRecordInput {
                host: host.as_str().to_owned(),
                status,
                elapsed_ms,
                observed_at_ms: now_ms()?,
            },
        )
        .await
}
