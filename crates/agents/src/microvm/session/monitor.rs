use super::*;

pub(super) fn advance_sequence(sequence: &AtomicU64, id: &MicroVmSessionId) -> Result<u64> {
    sequence
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
            value.checked_add(OUTPUT_SEQUENCE_STEP)
        })
        .map(|value| value + OUTPUT_SEQUENCE_STEP)
        .map_err(|_| failed(MicroVmStage::Stream, id))
}

impl EgressPeer for SessionInner {
    fn session_id(&self) -> &MicroVmSessionId {
        &self.description.session_id
    }

    fn nonce(&self) -> &[u8; HOST_NONCE_BYTES] {
        &self.nonce
    }

    fn egress_revision(&self) -> u64 {
        self.egress_revision
    }

    fn gateway(&self) -> &dyn SessionGateway {
        self.services.gateway.as_ref()
    }

    fn transport(&self) -> Arc<dyn GuestTransport> {
        Arc::clone(&self.services.transport)
    }

    fn egress_send_lock(&self) -> &Mutex<()> {
        &self.egress_send_lock
    }

    fn next_sequence(&self) -> Result<u64> {
        advance_sequence(&self.sequence, &self.description.session_id)
    }

    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    fn stopped(&self) -> watch::Receiver<bool> {
        self.stopped_tx.subscribe()
    }

    fn emit_egress<'a>(
        &'a self,
        decision: GatewayEgressDecision,
        flow: &'a EgressFlow,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(self.record_egress(decision, flow))
    }
}

impl SessionInner {
    pub(super) fn absorb_egress_after_exit(&self, denied: bool) -> Result<bool> {
        if !self.terminal_event.load(Ordering::Acquire) {
            return Ok(false);
        }
        if denied {
            record_host_failure(
                self,
                &refused(MicroVmStage::Egress, MicroVmRefusal::EgressDenied),
                MicroVmStage::Egress,
            )?;
        }
        Ok(true)
    }

    async fn record_egress(
        &self,
        decision: GatewayEgressDecision,
        flow: &EgressFlow,
    ) -> Result<bool> {
        let denied = matches!(
            decision.verdict,
            GatewayEgressVerdict::Denied(reason) if reason.decides_the_run()
        );
        let reserved = tokio::time::timeout(EGRESS_EVENT_TIMEOUT, self.event_tx.reserve()).await;
        let _guard = lock(&self.event_lock, &self.description.session_id)?;
        if self.stopping.load(Ordering::Acquire) {
            return Err(failed(MicroVmStage::Egress, &self.description.session_id));
        }
        if self.absorb_egress_after_exit(denied)? {
            return Ok(true);
        }
        let permit = match reserved {
            Ok(result) => {
                result.map_err(|_| failed(MicroVmStage::Egress, &self.description.session_id))?
            }
            Err(_) => {
                let slot = lock(&flow.decision_slot, &self.description.session_id)?
                    .take()
                    .ok_or_else(|| failed(MicroVmStage::Egress, &self.description.session_id))?;
                let sequence = self.next_sequence()?;
                let reason = match decision.verdict {
                    GatewayEgressVerdict::Denied(reason) => reason,
                    GatewayEgressVerdict::Allowed { .. } => EgressDenyReason::TransportFailed,
                };
                slot.send(SessionEvent::EgressDenied { sequence, host: decision.host, reason });
                return Ok(false);
            }
        };
        let sequence = self.next_sequence()?;
        let event = match decision.verdict {
            GatewayEgressVerdict::Allowed { status, elapsed_ms } => {
                SessionEvent::EgressAllowed { sequence, host: decision.host, status, elapsed_ms }
            }
            GatewayEgressVerdict::Denied(reason) => {
                SessionEvent::EgressDenied { sequence, host: decision.host, reason }
            }
        };
        permit.send(event);
        Ok(true)
    }

    pub(super) fn emit_socket_stalled(&self) -> Result<()> {
        let _guard = lock(&self.event_lock, &self.description.session_id)?;
        if self.absorb_egress_after_exit(true)? {
            return Ok(());
        }
        let sequence = self.next_sequence()?;
        let host = EgressHost::try_from(INVALID_EGRESS_HOST.to_owned())?;
        let slot = lock(&self.socket_stalled_slot, &self.description.session_id)?
            .take()
            .ok_or_else(|| failed(MicroVmStage::Egress, &self.description.session_id))?;
        slot.send(SessionEvent::EgressDenied {
            sequence,
            host,
            reason: EgressDenyReason::SocketStalled,
        });
        Ok(())
    }

    pub(super) fn emit_flow_limit(&self) -> Result<()> {
        let _guard = lock(&self.event_lock, &self.description.session_id)?;
        if self.absorb_egress_after_exit(true)? {
            return Ok(());
        }
        let sequence = self.next_sequence()?;
        let host = EgressHost::try_from(INVALID_EGRESS_HOST.to_owned())?;
        let event =
            SessionEvent::EgressDenied { sequence, host, reason: EgressDenyReason::FlowLimit };
        match self.event_tx.try_reserve() {
            Ok(permit) => permit.send(event),
            Err(mpsc::error::TrySendError::Full(_)) => {
                let slot =
                    lock(&self.flow_limit_slots, &self.description.session_id)?.pop().ok_or_else(
                        || refused(MicroVmStage::Egress, MicroVmRefusal::EgressSocketStalled),
                    )?;
                slot.send(event);
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                return Err(failed(MicroVmStage::Egress, &self.description.session_id));
            }
        }
        Ok(())
    }

    pub(super) fn emit_exit_event(&self, outcome: &GuestExit) -> Result<()> {
        let _event_guard = lock(&self.event_lock, &self.description.session_id)?;
        if !self.terminal_event.swap(true, Ordering::AcqRel) {
            let sequence = self.next_sequence()?;
            if !self.event_tx.is_closed() {
                let slot = lock(&self.exit_slot, &self.description.session_id)?
                    .take()
                    .ok_or_else(|| failed(MicroVmStage::Stream, &self.description.session_id))?;
                slot.send(SessionEvent::Exited { sequence, outcome: outcome.clone() });
            }
        }
        Ok(())
    }

    pub(super) fn emit_exit(&self, outcome: GuestExit) -> Result<()> {
        let event = self.emit_exit_event(&outcome);
        self.status_tx.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(outcome)));
        event
    }
}

pub(super) fn replenish_egress_decision_slots(
    inner: &SessionInner,
    active_requests: usize,
    slots: &mut Vec<mpsc::OwnedPermit<SessionEvent>>,
) -> Result<()> {
    while slots.len() + active_requests < MAX_PENDING_EGRESS_REQUESTS {
        match inner.event_tx.clone().try_reserve_owned() {
            Ok(slot) => slots.push(slot),
            Err(mpsc::error::TrySendError::Full(_)) => break,
            Err(mpsc::error::TrySendError::Closed(_)) => {
                return Err(failed(MicroVmStage::Egress, &inner.description.session_id));
            }
        }
    }
    Ok(())
}

pub(super) async fn monitor(
    inner: Arc<SessionInner>,
    mut egress_decision_slots: Vec<mpsc::OwnedPermit<SessionEvent>>,
) {
    let started = tokio::time::Instant::from_std(inner.services.clock.now());
    let out_of_time = inner.run_clock.expired(started, inner.limits.runtime);
    tokio::pin!(out_of_time);
    let mut stopped = inner.stopped_tx.subscribe();
    let mut requests = tokio::task::JoinSet::new();
    let mut refusals = tokio::task::JoinSet::new();
    let mut uploads = tokio::task::JoinSet::new();
    let mut staged_body = StagedBody::default();
    let mut retired_upgrades = VecDeque::new();
    let mut egress_flows: BTreeMap<u64, Arc<EgressFlow>> = BTreeMap::new();
    let mut worktree_scans = tokio::task::JoinSet::new();
    let mut next_worktree_check = tokio::time::Instant::now() + WORKTREE_CHECK_INTERVAL;
    let outcome = loop {
        if *stopped.borrow() {
            return;
        }
        if let Err(error) =
            replenish_egress_decision_slots(&inner, requests.len(), &mut egress_decision_slots)
        {
            break Err(error);
        }
        tokio::select! {
            biased;
            exit = inner.backend.wait() => break exit,
            changed = stopped.changed() => {
                if changed.is_ok() && *stopped.borrow() { return; }
                break Err(failed(MicroVmStage::Stop, &inner.description.session_id));
            }
            () = &mut out_of_time => {
                break Err(failed(MicroVmStage::Stream, &inner.description.session_id));
            }
            result = requests.join_next(), if !requests.is_empty() => {
                match result {
                    Some(Ok((request_id, Ok(())))) => {
                        if let Some(flow) = egress_flows.remove(&request_id) {
                            flow.cancelled.send_replace(true);
                            let upgraded = lock(&flow.duplex, &inner.description.session_id)
                                .map(|sender| sender.is_some());
                            match upgraded {
                                Ok(true) => {
                                    if retired_upgrades.len() == MAX_RETIRED_EGRESS_UPGRADES {
                                        retired_upgrades.pop_front();
                                    }
                                    retired_upgrades.push_back(request_id);
                                }
                                Ok(false) => {}
                                Err(error) => break Err(error),
                            }
                        }
                    }
                    Some(Ok((_, Err(error @ Error::MicroVmRefused { reason: MicroVmRefusal::EgressSocketStalled, .. })))) => {
                        if let Err(event_error) = inner.emit_socket_stalled() {
                            break Err(error.with_cleanup(event_error));
                        }
                        break Err(error);
                    }
                    Some(Ok((_, Err(error)))) => break Err(error),
                    Some(Err(error)) => break Err(egress_join_error(Some(error))),
                    None => break Err(egress_join_error(None)),
                }
            }
            result = uploads.join_next(), if !uploads.is_empty() => {
                match result {
                    Some(Ok(Ok(()))) => {}
                    Some(Ok(Err(error))) => break Err(error),
                    Some(Err(error)) => break Err(egress_join_error(Some(error))),
                    None => break Err(egress_join_error(None)),
                }
            }
            result = refusals.join_next(), if !refusals.is_empty() => {
                if let Err(error) = complete_egress_refusal(&inner, result) {
                    break Err(error);
                }
            }
            result = worktree_scans.join_next(), if !worktree_scans.is_empty() => {
                match result {
                    Some(Ok(Ok(()))) => {
                        next_worktree_check = tokio::time::Instant::now() + WORKTREE_CHECK_INTERVAL;
                    }
                    Some(Ok(Err(error))) => break Err(error),
                    Some(Err(error)) => break Err(worktree_scan_join_error(Some(error))),
                    None => break Err(worktree_scan_join_error(None)),
                }
            }
            _ = tokio::time::sleep_until(next_worktree_check), if worktree_scans.is_empty() && !inner.stopping.load(Ordering::Acquire) => {
                let scan_inner = Arc::clone(&inner);
                worktree_scans.spawn_blocking(move || {
                    let _scan_guard = scan_inner.worktree_scan_lock.blocking_read();
                    if scan_inner.stopping.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    let share = lock(&scan_inner.share, &scan_inner.description.session_id)?
                        .as_ref()
                        .cloned()
                        .ok_or_else(|| Error::MicroVmHostRejected { cause: Box::new(HostFailureCause::new(HostOperation::Scan, MicroVmStage::ShareRevalidation, HostPredicate::SharePresent)) })?;
                    share.revalidate()
                });
            }
            _ = inner.event_tx.closed() => break Ok(GuestExit::Lost),
            frame = inner.services.transport.next() => {
                let result = match frame {
                    Ok(frame) if frame.channel() == GuestChannel::Egress => {
                        let validation = lock(&inner.event_lock, &inner.description.session_id)
                            .and_then(|_guard| {
                                lock(&inner.validator, &inner.description.session_id)?
                                    .accept(&frame)
                            })
                            .and_then(|()| replenish_egress_decision_slots(
                                &inner,
                                requests.len(),
                                &mut egress_decision_slots,
                            ));
                        if validation.is_ok() && frame.payload().first() == Some(&EGRESS_BODY) {
                            staged_body.append(&frame.payload()[EGRESS_OPCODE_BYTES..]);
                            validation
                        } else if validation.is_ok() && matches!(frame.payload().first(), Some(&EGRESS_CREDIT) | Some(&EGRESS_CANCEL) | Some(&EGRESS_DUPLEX_DATA)) {
                            accept_egress_control(&inner, &mut egress_flows, &retired_upgrades, &mut uploads, frame.payload())
                        } else if validation.is_ok()
                            && egress_flows.len() < MAX_PENDING_EGRESS_REQUESTS
                            && let Some(decision_slot) = egress_decision_slots.pop()
                        {
                            let request_id = frame.sequence();
                            let pending = egress_flows.values().map(|flow| flow.body_bytes).sum();
                            let staged = std::mem::take(&mut staged_body).beside(pending);
                            let mut flow = match egress_initial_credit(frame.payload()) {
                                Ok(credits) => EgressFlow::new(credits, Some(decision_slot)),
                                Err(_) => EgressFlow::new(EGRESS_ERROR_REPLY_CREDITS, Some(decision_slot)),
                            };
                            flow.body_bytes = staged.len();
                            let flow = Arc::new(flow);
                            egress_flows.insert(request_id, Arc::clone(&flow));
                            let request_inner = Arc::clone(&inner);
                            requests.spawn(async move {
                                (request_id, accept_egress(&request_inner, frame, staged, &flow).await)
                            });
                            validation
                        } else if validation.is_ok() {
                            staged_body = StagedBody::default();
                            if let Err(error) = inner.emit_flow_limit() {
                                if let Err(event_error) = inner.emit_socket_stalled() {
                                    break Err(error.with_cleanup(event_error));
                                }
                                break Err(error);
                            }
                            if refusals.len() >= MAX_PENDING_EGRESS_REFUSALS {
                                if let Some(completed) = refusals.try_join_next() {
                                    if let Err(error) = complete_egress_refusal(&inner, Some(completed)) {
                                        break Err(error);
                                    }
                                } else {
                                    let error = refused(MicroVmStage::Egress, MicroVmRefusal::EgressSocketStalled);
                                    if let Err(event_error) = inner.emit_socket_stalled() {
                                        break Err(error.with_cleanup(event_error));
                                    }
                                    break Err(error);
                                }
                            }
                            let refusal_inner = Arc::clone(&inner);
                            let request_id = frame.sequence();
                            let refusal_host = match EgressHost::try_from(INVALID_EGRESS_HOST.to_owned()) {
                                Ok(host) => host,
                                Err(error) => break Err(error),
                            };
                            refusals.spawn(async move {
                                send_egress_response(
                                    &refusal_inner,
                                    request_id,
                                    &refusal_host,
                                    Err(failed(MicroVmStage::Egress, &refusal_inner.description.session_id)),
                                    &EgressFlow::new(EGRESS_ERROR_REPLY_CREDITS, None),
                                ).await
                            });
                            Ok(())
                        } else {
                            validation
                        }
                    }
                    Ok(frame) => accept_output(&inner, frame),
                    Err(error) => Err(error),
                };
                match result {
                    Ok(()) => {}
                    Err(error) => break Err(error),
                }
            }
        }
    };
    let recorded = match &outcome {
        Err(error) => record_host_failure(&inner, error, MicroVmStage::Stream),
        Ok(_) => lock(&inner.exit, &inner.description.session_id).map(|mut slot| {
            if slot.is_none() {
                *slot = Some(GuestExit::Failed { stage: MicroVmStage::Stream });
            }
        }),
    };
    let failure = outcome.is_err() || recorded.is_err();
    let _ = stop_inner_with_failure(&inner, DEFAULT_STOP_GRACE, failure).await;
}

pub fn ends_run(error: &Error) -> bool {
    matches!(
        error,
        Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed }
            | Error::ModelKeyRefused {
                reason: ModelKeyRefusal::SpendingLimit
                    | ModelKeyRefusal::PriceUnknown
                    | ModelKeyRefusal::InvalidKey
                    | ModelKeyRefusal::NoCredit
            }
    )
}

pub fn failed_guest_exit(error: &Error, stage: MicroVmStage) -> GuestExit {
    match error.root_cause() {
        Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed } => {
            GuestExit::SubscriptionRefreshFailed
        }
        Error::ModelKeyRefused { reason } => GuestExit::ModelKeyRefused { reason: *reason },
        _ => {
            GuestExit::HostRejected { cause: Box::new(HostFailureCause::from_error(error, stage)) }
        }
    }
}

pub fn worktree_scan_join_error(error: Option<tokio::task::JoinError>) -> Error {
    host_join_error(error, HostOperation::ScanJoin, MicroVmStage::ShareRevalidation)
}

pub(super) fn egress_join_error(error: Option<tokio::task::JoinError>) -> Error {
    host_join_error(error, HostOperation::EgressJoin, MicroVmStage::Egress)
}

pub(super) fn host_join_error(
    error: Option<tokio::task::JoinError>,
    operation: HostOperation,
    phase: MicroVmStage,
) -> Error {
    let mut cause = HostFailureCause::new(operation, phase, HostPredicate::TaskCompleted);
    cause.source = match error {
        Some(error) if error.is_panic() => HostFailureSource::TaskPanicked,
        Some(_) => HostFailureSource::TaskCancelled,
        None => HostFailureSource::TaskMissing,
    };
    Error::MicroVmHostRejected { cause: Box::new(cause) }
}

pub(super) const MAX_HOST_CLEANUP_CAUSES: usize = 4;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HostFailureDiagnostic<'a> {
    pub(super) session_id: &'a MicroVmSessionId,
    pub(super) run_id: AgentRunId,
    pub(super) timestamp_ms: u128,
    pub(super) first_failure: &'a HostFailureCause,
    pub(super) cleanup_failures: Vec<HostFailureCause>,
    pub(super) cleanup_truncated: bool,
}

pub(super) fn record_host_failure(
    inner: &SessionInner,
    error: &Error,
    stage: MicroVmStage,
) -> Result<()> {
    let id = &inner.description.session_id;
    if inner.stopping.load(Ordering::Acquire)
        && !matches!(
            error.root_cause(),
            Error::MicroVmHostRejected { .. }
                | Error::MicroVmRefused {
                    reason: MicroVmRefusal::GuestProtocolVersionSkew { .. }
                        | MicroVmRefusal::EgressDenied,
                    ..
                }
        )
    {
        return Ok(());
    }
    let mut first = lock(&inner.first_host_failure, id)?;
    if first.is_some() {
        return Ok(());
    }
    let cause = HostFailureCause::from_error(error, stage);
    *first = Some(cause.clone());
    *lock(&inner.exit, id)? = Some(failed_guest_exit(error, stage));
    let written = write_host_failure_diagnostic(inner, error, &cause);
    if let Err(write_error) = &written {
        *lock(&inner.diagnostic_failure, id)? =
            Some(HostFailureCause::from_error(write_error, MicroVmStage::Stop));
    }
    written
}

pub(super) fn write_host_failure_diagnostic(
    inner: &SessionInner,
    error: &Error,
    cause: &HostFailureCause,
) -> Result<()> {
    let id = &inner.description.session_id;
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| failed(MicroVmStage::Stop, id))?
        .as_millis();
    let mut cleanup_failures = Vec::new();
    let mut pending = vec![error];
    let mut primary = true;
    let mut cleanup_truncated = false;
    while let Some(current) = pending.pop() {
        if let Some(cleanup) = current.cleanup() {
            pending.push(cleanup);
        }
        if let Some(first) = current.primary() {
            pending.push(first);
            continue;
        }
        if primary {
            primary = false;
            continue;
        }
        if cleanup_failures.len() == MAX_HOST_CLEANUP_CAUSES {
            cleanup_truncated = true;
            break;
        }
        cleanup_failures.push(HostFailureCause::from_error(current, MicroVmStage::Stop));
    }
    let mut diagnostic = HostFailureDiagnostic {
        session_id: id,
        run_id: inner.description.run_id,
        timestamp_ms,
        first_failure: cause,
        cleanup_truncated,
        cleanup_failures,
    };
    let bytes = loop {
        let bytes = serde_json::to_vec(&diagnostic).map_err(|_| failed(MicroVmStage::Stop, id))?;
        if bytes.len() <= crate::microvm::overlay::MAX_HOST_FAILURE_DIAGNOSTIC_BYTES {
            break bytes;
        }
        diagnostic.cleanup_failures.pop().ok_or_else(|| failed(MicroVmStage::Stop, id))?;
        diagnostic.cleanup_truncated = true;
    };
    let scratch = lock(&inner.scratch, id)?;
    scratch
        .as_ref()
        .ok_or_else(|| failed(MicroVmStage::Stop, id))?
        .write_host_failure_diagnostic(&bytes)
}
