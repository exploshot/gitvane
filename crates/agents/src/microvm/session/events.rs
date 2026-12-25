use super::*;

pub(super) fn forward_cli_event(inner: &SessionInner, event: SessionEvent) -> Result<()> {
    let bytes = match &event {
        SessionEvent::Stdout { bytes, .. } | SessionEvent::Stderr { bytes, .. } => {
            u64::try_from(bytes.as_slice().len())
                .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))?
        }
        SessionEvent::OutputTruncated { .. } => 0,
        _ => return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol)),
    };
    let mut stopped = inner.stopped_tx.subscribe();
    if inner.stopping.load(Ordering::Acquire) || *stopped.borrow() {
        return Err(failed(MicroVmStage::Stream, &inner.description.session_id));
    }
    let permits = inner.runtime.block_on(async {
        tokio::select! {
            permits = inner.event_tx.reserve_many(OUTPUT_EVENT_RESERVATION + 1) => permits
                .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id)),
            _ = stopped.changed() => Err(failed(MicroVmStage::Stream, &inner.description.session_id)),
        }
    })?;
    let _guard = lock(&inner.event_lock, &inner.description.session_id)?;
    if inner.stopping.load(Ordering::Acquire) {
        return Err(failed(MicroVmStage::Stream, &inner.description.session_id));
    }
    let previous = inner
        .output_bytes
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |total| total.checked_add(bytes))
        .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))?;
    if previous.checked_add(bytes).is_none_or(|total| total > inner.limits.output_bytes) {
        return Err(failed(MicroVmStage::Stream, &inner.description.session_id));
    }
    let sequence = inner.next_sequence()?;
    let event = match event {
        SessionEvent::Stdout { bytes, .. } => SessionEvent::Stdout { sequence, bytes },
        SessionEvent::Stderr { bytes, .. } => SessionEvent::Stderr { sequence, bytes },
        SessionEvent::OutputTruncated { dropped_bytes, .. } => {
            SessionEvent::OutputTruncated { sequence, dropped_bytes }
        }
        _ => return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol)),
    };
    let mut permits = permits;
    let permit = permits
        .next()
        .ok_or_else(|| failed(MicroVmStage::Stream, &inner.description.session_id))?;
    permit.send(event);
    Ok(())
}

pub(super) fn accept_output(inner: &SessionInner, frame: GuestFrame) -> Result<()> {
    let _event_guard = lock(&inner.event_lock, &inner.description.session_id)?;
    if inner.stopping.load(Ordering::Acquire) {
        return Ok(());
    }
    lock(&inner.validator, &inner.description.session_id)?.accept(&frame)?;
    if frame.channel() == GuestChannel::Control {
        let exit: GuestExit = serde_json::from_slice(frame.payload())
            .map_err(|_| refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol))?;
        if matches!(
            exit,
            GuestExit::Lost
                | GuestExit::Failed { .. }
                | GuestExit::HostRejected { .. }
                | GuestExit::Refused { .. }
                | GuestExit::SubscriptionRefreshFailed
                | GuestExit::ModelKeyRefused { .. }
        ) {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        let mut recorded = lock(&inner.exit, &inner.description.session_id)?;
        if recorded.is_some() {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        *recorded = Some(exit);
        return Ok(());
    }
    if !matches!(frame.channel(), GuestChannel::Stdio(StdioChannel::Stdout | StdioChannel::Stderr))
    {
        return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
    }
    let bytes = u64::try_from(frame.payload().len())
        .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))?;
    let charged_bytes = bytes.max(EMPTY_FRAME_CHARGE_BYTES);
    let previous = inner
        .output_bytes
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |total| total.checked_add(charged_bytes))
        .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))?;
    let total = previous
        .checked_add(charged_bytes)
        .ok_or_else(|| failed(MicroVmStage::Stream, &inner.description.session_id))?;
    if total > inner.limits.output_bytes
        || (!frame.payload().is_empty() && inner.event_tx.capacity() <= OUTPUT_EVENT_RESERVATION)
    {
        let sequence = inner.next_sequence()?;
        let event = if frame.payload().is_empty() {
            SessionEvent::OutputFrameLimitExceeded { sequence }
        } else {
            SessionEvent::OutputTruncated { sequence, dropped_bytes: bytes }
        };
        inner
            .event_tx
            .try_send(event)
            .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))?;
        return Err(failed(MicroVmStage::Stream, &inner.description.session_id));
    }
    if frame.payload().is_empty() {
        return Ok(());
    }
    let event_bytes = EventBytes::try_from(frame.payload().to_vec())?;
    let sequence = inner.next_sequence()?;
    let event = match frame.channel() {
        GuestChannel::Stdio(StdioChannel::Stdout) => {
            SessionEvent::Stdout { sequence, bytes: event_bytes }
        }
        GuestChannel::Stdio(StdioChannel::Stderr) => {
            SessionEvent::Stderr { sequence, bytes: event_bytes }
        }
        _ => return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol)),
    };
    inner
        .event_tx
        .try_send(event)
        .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))
}

pub(super) fn bounded_guest_mcp_exchange(
    inner: &Arc<SessionInner>,
    frame: GuestFrame,
) -> Result<GuestFrame> {
    let transport = Arc::clone(&inner.services.transport);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let exchange = std::thread::Builder::new()
        .spawn(move || {
            let _ = sender.send(transport.exchange_bounded(frame, GUEST_MCP_EXCHANGE_TIMEOUT));
        })
        .map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::ServerLaunchRejected })?;
    let result = receiver.recv_timeout(GUEST_MCP_EXCHANGE_TIMEOUT);
    if result.is_err() {
        inner.stopping.store(true, Ordering::Release);
        let _ = inner.services.transport.abort_exchange();
    }
    exchange
        .join()
        .map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::ServerLaunchRejected })?;
    result.map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::TimedOut })?
}

pub(super) fn revoke_guest_mcp_server(inner: &Arc<SessionInner>, server_id: &str) -> Result<()> {
    let mut payload = GUEST_MCP_REVOKE_COMMAND.to_vec();
    payload.extend_from_slice(server_id.as_bytes());
    let mut expected_reply = GUEST_MCP_REVOKED_REPLY.to_vec();
    expected_reply.extend_from_slice(server_id.as_bytes());
    verified_guest_mcp_exchange(inner, payload, &expected_reply)
}

pub(super) fn verified_guest_mcp_exchange(
    inner: &Arc<SessionInner>,
    payload: Vec<u8>,
    expected_reply: &[u8],
) -> Result<()> {
    let id = &inner.description.session_id;
    let frame = GuestFrame::new(
        GuestChannel::Control,
        id.clone(),
        inner.nonce,
        inner.next_sequence()?,
        payload,
        FrameLimits::default(),
    )?;
    let expected_sequence = frame
        .sequence()
        .checked_add(OUTPUT_SEQUENCE_STEP)
        .ok_or_else(|| failed(MicroVmStage::Stream, id))?;
    let reply = bounded_guest_mcp_exchange(inner, frame)?;
    if reply.channel() != GuestChannel::Control
        || reply.session_id() != id
        || reply.nonce() != &inner.nonce
        || reply.sequence() != expected_sequence
        || reply.payload() != expected_reply
    {
        return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
    }
    Ok(())
}
