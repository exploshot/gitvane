use super::*;

pub(super) fn complete_egress_refusal(
    inner: &SessionInner,
    result: Option<std::result::Result<Result<()>, tokio::task::JoinError>>,
) -> Result<()> {
    match result {
        Some(Ok(Ok(()))) => Ok(()),
        Some(Ok(Err(
            error @ Error::MicroVmRefused { reason: MicroVmRefusal::EgressSocketStalled, .. },
        ))) => match inner.emit_socket_stalled() {
            Ok(()) => Err(error),
            Err(event_error) => Err(error.with_cleanup(event_error)),
        },
        Some(Ok(Err(error))) => Err(error),
        Some(Err(error)) => Err(egress_join_error(Some(error))),
        None => Err(egress_join_error(None)),
    }
}

pub(super) trait EgressPeer: Send + Sync + 'static {
    fn session_id(&self) -> &MicroVmSessionId;
    fn nonce(&self) -> &[u8; HOST_NONCE_BYTES];
    fn egress_revision(&self) -> u64;
    fn gateway(&self) -> &dyn SessionGateway;
    fn transport(&self) -> Arc<dyn GuestTransport>;
    fn egress_send_lock(&self) -> &Mutex<()>;
    fn next_sequence(&self) -> Result<u64>;
    fn stopping(&self) -> bool;
    fn stopped(&self) -> watch::Receiver<bool>;
    fn emit_egress<'a>(
        &'a self,
        decision: GatewayEgressDecision,
        flow: &'a EgressFlow,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>>;
}

#[derive(Default)]
pub(super) struct StagedBody {
    bytes: Vec<u8>,
    too_large: bool,
}

impl StagedBody {
    pub(super) fn append(&mut self, chunk: &[u8]) {
        if chunk.is_empty() || chunk.len() > MAX_EGRESS_BODY_BYTES.saturating_sub(self.bytes.len())
        {
            self.refuse();
        }
        if !self.too_large {
            self.bytes.extend_from_slice(chunk);
        }
    }

    pub(super) fn beside(mut self, pending: usize) -> Self {
        if self.bytes.len() > MAX_EGRESS_PENDING_BODY_BYTES.saturating_sub(pending) {
            self.refuse();
        }
        self
    }

    pub(super) fn len(&self) -> usize {
        self.bytes.len()
    }

    fn refuse(&mut self) {
        self.too_large = true;
        self.bytes = Vec::new();
    }

    fn attach(self, request: &mut GatewayEgressRequest) -> Option<EgressDenyReason> {
        if self.too_large {
            return Some(EgressDenyReason::RequestTooLarge);
        }
        if self.bytes.is_empty() {
            return None;
        }
        if !request.body.is_empty() {
            return Some(EgressDenyReason::InvalidRequest);
        }
        request.body = self.bytes;
        None
    }
}

pub(super) struct EgressFlow {
    pub(super) body_bytes: usize,
    pub(super) credits: Semaphore,
    pub(super) cancelled: watch::Sender<bool>,
    pub(super) decision_slot: Mutex<Option<mpsc::OwnedPermit<SessionEvent>>>,
    pub(super) duplex: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    pub(super) duplex_bytes: AtomicUsize,
    pub(super) byte_limit: AtomicUsize,
    pub(super) upload_pending: AtomicBool,
}

impl EgressFlow {
    pub(super) fn new(
        credits: usize,
        decision_slot: Option<mpsc::OwnedPermit<SessionEvent>>,
    ) -> Self {
        let (cancelled, _) = watch::channel(false);
        Self {
            body_bytes: 0,
            credits: Semaphore::new(credits),
            cancelled,
            decision_slot: Mutex::new(decision_slot),
            duplex: Mutex::new(None),
            duplex_bytes: AtomicUsize::new(0),
            byte_limit: AtomicUsize::new(MAX_EGRESS_STREAM_BYTES),
            upload_pending: AtomicBool::new(false),
        }
    }

    pub(super) async fn cancelled(&self) {
        let mut receiver = self.cancelled.subscribe();
        while !*receiver.borrow() {
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }

    pub(super) async fn reserve(
        &self,
        id: &MicroVmSessionId,
    ) -> Result<Option<tokio::sync::SemaphorePermit<'_>>> {
        tokio::select! {
            biased;
            () = self.cancelled() => Ok(None),
            permit = self.credits.acquire() => permit.map(Some)
                .map_err(|_| failed(MicroVmStage::Egress, id)),
        }
    }
}

pub(super) fn egress_initial_credit(payload: &[u8]) -> Result<usize> {
    let invalid = invalid_egress_protocol;
    if payload.first() != Some(&EGRESS_REQUEST) {
        return Err(invalid());
    }
    let bytes: [u8; EGRESS_CREDIT_BYTES] = payload
        .get(EGRESS_OPCODE_BYTES..EGRESS_OPCODE_BYTES + EGRESS_CREDIT_BYTES)
        .ok_or_else(invalid)?
        .try_into()
        .map_err(|_| invalid())?;
    let credits = usize::try_from(u32::from_be_bytes(bytes)).map_err(|_| invalid())?;
    if credits == 0 || credits > MAX_QUEUED_EGRESS_REPLY_FRAMES {
        return Err(invalid());
    }
    Ok(credits)
}

pub(super) fn accept_egress_control<P: EgressPeer>(
    inner: &Arc<P>,
    flows: &mut BTreeMap<u64, Arc<EgressFlow>>,
    retired_upgrades: &VecDeque<u64>,
    uploads: &mut tokio::task::JoinSet<Result<()>>,
    payload: &[u8],
) -> Result<()> {
    let request_id = payload
        .get(EGRESS_OPCODE_BYTES..EGRESS_OPCODE_BYTES + EGRESS_REQUEST_ID_BYTES)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u64::from_be_bytes)
        .ok_or_else(invalid_egress_protocol)?;
    match payload.first() {
        Some(&EGRESS_DUPLEX_DATA) => {
            let invalid = invalid_egress_protocol;
            let data = &payload[EGRESS_OPCODE_BYTES + EGRESS_REQUEST_ID_BYTES..];
            if data.is_empty() || data.len() > MAX_EGRESS_DUPLEX_CHUNK_BYTES {
                return Err(invalid());
            }
            if retired_upgrades.contains(&request_id) {
                return Ok(());
            }
            let flow = flows.get(&request_id).ok_or_else(invalid)?;
            let sender =
                flow.duplex.lock().map_err(|_| invalid())?.as_ref().ok_or_else(invalid)?.clone();
            let limit = flow.byte_limit.load(Ordering::Acquire);
            flow.duplex_bytes
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |total| {
                    total.checked_add(data.len()).filter(|total| *total <= limit)
                })
                .map_err(|_| invalid())?;
            if uploads.len() >= MAX_PENDING_EGRESS_UPLOADS
                || flow.upload_pending.swap(true, Ordering::AcqRel)
            {
                return Err(invalid());
            }
            let inner = Arc::clone(inner);
            let flow = Arc::clone(flow);
            let data = data.to_vec();
            uploads.spawn(async move {
                tokio::select! {
                    biased;
                    () = flow.cancelled() => return Ok(()),
                    () = sender.closed() => return Ok(()),
                    permit = sender.reserve() => {
                        match permit {
                            Ok(permit) => { permit.send(data); }
                            Err(_) => {
                                send_egress_stream_frame(&inner, request_id,
                                    vec![EGRESS_STREAM_FAILED], &flow).await?;
                                flow.cancelled.send_replace(true);
                                return Ok(());
                            }
                        }
                    }
                }
                flow.upload_pending.store(false, Ordering::Release);
                send_egress_stream_frame(&inner, request_id, vec![EGRESS_UPLOAD_CREDIT], &flow)
                    .await?;
                Ok(())
            });
            Ok(())
        }
        Some(&EGRESS_CANCEL) if payload.len() == EGRESS_OPCODE_BYTES + EGRESS_REQUEST_ID_BYTES => {
            if let Some(flow) = flows.remove(&request_id) {
                flow.cancelled.send_replace(true);
            }
            Ok(())
        }
        Some(&EGRESS_CREDIT)
            if payload.len()
                == EGRESS_OPCODE_BYTES + EGRESS_REQUEST_ID_BYTES + EGRESS_CREDIT_BYTES =>
        {
            let bytes: [u8; EGRESS_CREDIT_BYTES] = payload
                [EGRESS_OPCODE_BYTES + EGRESS_REQUEST_ID_BYTES..]
                .try_into()
                .map_err(|_| invalid_egress_protocol())?;
            let credits = usize::try_from(u32::from_be_bytes(bytes))
                .map_err(|_| invalid_egress_protocol())?;
            if credits == 0 || credits > MAX_QUEUED_EGRESS_REPLY_FRAMES {
                return Err(invalid_egress_protocol());
            }
            if let Some(flow) = flows.get(&request_id) {
                if flow.credits.available_permits() + credits > MAX_QUEUED_EGRESS_REPLY_FRAMES {
                    return Err(invalid_egress_protocol());
                }
                flow.credits.add_permits(credits);
            }
            Ok(())
        }
        _ => Err(invalid_egress_protocol()),
    }
}

pub(super) async fn accept_egress<P: EgressPeer>(
    inner: &Arc<P>,
    frame: GuestFrame,
    staged: StagedBody,
    flow: &EgressFlow,
) -> Result<()> {
    let request_id = frame.sequence();
    let (mut outcome, response_host) = match frame
        .payload()
        .get(EGRESS_OPCODE_BYTES + EGRESS_CREDIT_BYTES..)
        .filter(|_| egress_initial_credit(frame.payload()).is_ok())
        .and_then(|payload| serde_json::from_slice::<GatewayEgressRequest>(payload).ok())
    {
        Some(mut request) => {
            let host = egress_event_host(&request.url)?;
            let response_host = host.clone();
            if let Some(reason) = staged.attach(&mut request) {
                let outcome = GatewayEgressOutcome {
                    decisions: vec![GatewayEgressDecision {
                        host,
                        verdict: GatewayEgressVerdict::Denied(reason),
                    }],
                    response: Err(refused(MicroVmStage::Egress, MicroVmRefusal::EgressDenied)),
                };
                (outcome, response_host)
            } else {
                let outcome = tokio::select! {
                biased;
                () = flow.cancelled() => return Ok(()),
                result = inner.gateway().request(
                    inner.session_id().clone(),
                    *inner.nonce(),
                    inner.egress_revision(),
                    request,
                ) => match result {
                    Ok(outcome) => outcome,
                    Err(error) => GatewayEgressOutcome {
                        decisions: vec![GatewayEgressDecision {
                            host,
                            verdict: GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed),
                        }],
                        response: Err(error),
                    },
                },
                };
                (outcome, response_host)
            }
        }
        None => {
            let host = EgressHost::try_from(INVALID_EGRESS_HOST.to_owned())?;
            (
                GatewayEgressOutcome {
                    decisions: vec![GatewayEgressDecision {
                        host: host.clone(),
                        verdict: GatewayEgressVerdict::Denied(EgressDenyReason::InvalidRequest),
                    }],
                    response: Err(invalid_egress_protocol()),
                },
                host,
            )
        }
    };
    if outcome.response.is_err()
        && !outcome
            .decisions
            .iter()
            .any(|decision| matches!(&decision.verdict, GatewayEgressVerdict::Denied(_)))
    {
        outcome.decisions.push(GatewayEgressDecision {
            host: response_host.clone(),
            verdict: GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed),
        });
    }
    let run_ending = outcome.response.as_ref().err().filter(|error| ends_run(error)).cloned();
    for decision in outcome.decisions {
        let delivery = inner.emit_egress(decision, flow).await;
        if !matches!(delivery, Ok(true)) {
            let error = match delivery {
                Ok(_) => failed(MicroVmStage::Egress, inner.session_id()),
                Err(error) => error,
            };
            send_egress_response(inner, request_id, &response_host, Err(error), flow).await?;
            return run_ending.map_or(Ok(()), Err);
        }
    }
    send_egress_response(inner, request_id, &response_host, outcome.response, flow).await?;
    run_ending.map_or(Ok(()), Err)
}

pub(super) fn egress_event_host(raw: &str) -> Result<EgressHost> {
    let host = match url::Url::parse(raw) {
        Ok(url) => match url.host_str() {
            Some(host) if EgressHost::try_from(host.to_owned()).is_ok() => host.to_owned(),
            _ => INVALID_EGRESS_HOST.to_owned(),
        },
        Err(_) => INVALID_EGRESS_HOST.to_owned(),
    };
    EgressHost::try_from(host)
}

pub(super) async fn send_egress_response<P: EgressPeer>(
    inner: &Arc<P>,
    request_id: u64,
    response_host: &EgressHost,
    response: Result<GatewayEgressResponse>,
    flow: &EgressFlow,
) -> Result<()> {
    let (status, body) = match response {
        Ok(response) => (response.status, response.body),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDnsTimedOut,
        }) => (EGRESS_UNAVAILABLE_STATUS, GatewayEgressBody::Complete(Vec::new())),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Egress, .. }) => {
            (EGRESS_DENIED_STATUS, GatewayEgressBody::Complete(Vec::new()))
        }
        Err(_) => (EGRESS_UNAVAILABLE_STATUS, GatewayEgressBody::Complete(Vec::new())),
    };
    let (body, stream_length, upgrade_accept) = match body {
        GatewayEgressBody::WebSocket { accept, sender, receiver } => {
            if status != EGRESS_WEBSOCKET_STATUS
                || accept.len() != EGRESS_WEBSOCKET_ACCEPT_BYTES
                || !accept
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte))
            {
                return Err(invalid_egress_protocol());
            }
            *lock(&flow.duplex, inner.session_id())? = Some(sender);
            (GatewayEgressBody::Streaming(receiver), EGRESS_WEBSOCKET_LENGTH, accept.into_bytes())
        }
        GatewayEgressBody::Tunnel { sender, receiver } => {
            if status != EGRESS_TUNNEL_STATUS {
                return Err(invalid_egress_protocol());
            }
            *lock(&flow.duplex, inner.session_id())? = Some(sender);
            flow.byte_limit.store(usize::MAX, Ordering::Release);
            (GatewayEgressBody::Streaming(receiver), EGRESS_TUNNEL_LENGTH, Vec::new())
        }
        body @ GatewayEgressBody::Chunked(_) => (body, EGRESS_CHUNKED_LENGTH, Vec::new()),
        body => (body, EGRESS_STREAM_LENGTH, Vec::new()),
    };
    match body {
        GatewayEgressBody::WebSocket { .. } | GatewayEgressBody::Tunnel { .. } => {
            Err(invalid_egress_protocol())
        }
        GatewayEgressBody::Complete(body) => {
            let length = u32::try_from(body.len()).map_err(|_| invalid_egress_protocol())?;
            let mut chunks = body.chunks(EGRESS_RESPONSE_CHUNK_BYTES);
            let mut first =
                Vec::with_capacity(EGRESS_RESPONSE_HEADER_BYTES + EGRESS_RESPONSE_CHUNK_BYTES);
            first.extend_from_slice(&status.to_be_bytes());
            first.extend_from_slice(&length.to_be_bytes());
            if let Some(chunk) = chunks.next() {
                first.extend_from_slice(chunk);
            }
            if !send_egress_stream_frame(inner, request_id, first, flow).await? {
                return Ok(());
            }
            for chunk in chunks {
                if !send_egress_stream_frame(inner, request_id, chunk.to_vec(), flow).await? {
                    return Ok(());
                }
            }
            Ok(())
        }
        GatewayEgressBody::Streaming(mut receiver) | GatewayEgressBody::Chunked(mut receiver) => {
            let mut first = Vec::with_capacity(EGRESS_RESPONSE_HEADER_BYTES);
            first.extend_from_slice(&status.to_be_bytes());
            first.extend_from_slice(&stream_length.to_be_bytes());
            first.extend_from_slice(&upgrade_accept);
            if !send_egress_stream_frame(inner, request_id, first, flow).await? {
                return Ok(());
            }
            let mut total = 0_usize;
            let mut stopped = inner.stopped();
            loop {
                if inner.stopping() || *stopped.borrow() {
                    return Ok(());
                }
                let Some(permit) = flow.reserve(inner.session_id()).await? else {
                    return Ok(());
                };
                let message = tokio::select! {
                    message = receiver.recv() => message,
                    () = flow.cancelled() => return Ok(()),
                    changed = stopped.changed() => {
                        if changed.is_err() || *stopped.borrow() {
                            return Ok(());
                        }
                        continue;
                    }
                };
                match message {
                    Some(Ok(Some(chunk))) if !chunk.is_empty() => {
                        total = match total.checked_add(chunk.len()) {
                            Some(length) if length <= flow.byte_limit.load(Ordering::Acquire) => {
                                length
                            }
                            _ => {
                                send_egress_frame(inner, request_id, vec![EGRESS_STREAM_FAILED])
                                    .await?;
                                permit.forget();
                                record_egress_stream_failure(inner, response_host, flow).await?;
                                break;
                            }
                        };
                        let mut first_permit = Some(permit);
                        for part in chunk.chunks(EGRESS_RESPONSE_CHUNK_BYTES - 1) {
                            let mut payload = Vec::with_capacity(part.len() + 1);
                            payload.push(EGRESS_STREAM_DATA);
                            payload.extend_from_slice(part);
                            if let Some(permit) = first_permit.take() {
                                send_egress_frame(inner, request_id, payload).await?;
                                permit.forget();
                            } else if !send_egress_stream_frame(inner, request_id, payload, flow)
                                .await?
                            {
                                return Ok(());
                            }
                        }
                    }
                    Some(Ok(None)) => {
                        send_egress_frame(inner, request_id, vec![EGRESS_STREAM_END]).await?;
                        permit.forget();
                        break;
                    }
                    Some(Err(
                        error
                        @ Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed },
                    )) => {
                        send_egress_frame(inner, request_id, vec![EGRESS_STREAM_FAILED]).await?;
                        permit.forget();
                        return Err(
                            match record_egress_stream_failure(inner, response_host, flow).await {
                                Ok(()) => error,
                                Err(event_error) => error.with_cleanup(event_error),
                            },
                        );
                    }
                    Some(Ok(Some(_))) | Some(Err(_)) | None => {
                        send_egress_frame(inner, request_id, vec![EGRESS_STREAM_FAILED]).await?;
                        permit.forget();
                        record_egress_stream_failure(inner, response_host, flow).await?;
                        break;
                    }
                }
            }
            Ok(())
        }
    }
}

pub(super) async fn record_egress_stream_failure<P: EgressPeer>(
    inner: &Arc<P>,
    host: &EgressHost,
    flow: &EgressFlow,
) -> Result<()> {
    inner
        .emit_egress(
            GatewayEgressDecision {
                host: host.clone(),
                verdict: GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed),
            },
            flow,
        )
        .await
        .map(|_| ())
}

pub(super) async fn send_egress_stream_frame<P: EgressPeer>(
    inner: &Arc<P>,
    request_id: u64,
    payload: Vec<u8>,
    flow: &EgressFlow,
) -> Result<bool> {
    let Some(permit) = flow.reserve(inner.session_id()).await? else {
        return Ok(false);
    };
    send_egress_frame(inner, request_id, payload).await?;
    permit.forget();
    Ok(true)
}

pub(super) async fn send_egress_frame<P: EgressPeer>(
    inner: &Arc<P>,
    request_id: u64,
    payload: Vec<u8>,
) -> Result<()> {
    let transport = inner.transport();
    let id = inner.session_id().clone();
    let request_inner = Arc::clone(inner);
    let mut addressed = Vec::with_capacity(EGRESS_REQUEST_ID_BYTES + payload.len());
    addressed.extend_from_slice(&request_id.to_be_bytes());
    addressed.extend_from_slice(&payload);
    let failed_id = id.clone();
    tokio::task::spawn_blocking(move || {
        let _guard = lock(request_inner.egress_send_lock(), &id)?;
        transport.send(GuestFrame::new(
            GuestChannel::Egress,
            id,
            *request_inner.nonce(),
            request_inner.next_sequence()?,
            addressed,
            FrameLimits::default(),
        )?)
    })
    .await
    .map_err(|_| failed(MicroVmStage::Egress, &failed_id))?
    .map_err(|_| refused(MicroVmStage::Egress, MicroVmRefusal::EgressSocketStalled))
}

fn invalid_egress_protocol() -> Error {
    refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol)
}
