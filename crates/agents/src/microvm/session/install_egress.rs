use super::*;
use crate::cli_driver::GUEST_EGRESS_BASE_URL;

const INSTALL_EGRESS_REVISION: u64 = 1;
const MAX_INSTALL_EGRESS_REQUESTS: usize = MAX_PENDING_EGRESS_REQUESTS * 2;
const LOOPBACK_HOSTS: &str = "localhost,127.0.0.1";
const MIRROR_PROXY: &str = "http_proxy";
const REGISTRY_ENVIRONMENT: [(&str, &str); 14] = [
    ("HTTPS_PROXY", GUEST_EGRESS_BASE_URL),
    ("https_proxy", GUEST_EGRESS_BASE_URL),
    ("NO_PROXY", LOOPBACK_HOSTS),
    ("no_proxy", LOOPBACK_HOSTS),
    ("NODE_EXTRA_CA_CERTS", GUEST_CA_CERTIFICATE),
    ("SSL_CERT_FILE", GUEST_CA_CERTIFICATE),
    ("REQUESTS_CA_BUNDLE", GUEST_CA_CERTIFICATE),
    ("PIP_CERT", GUEST_CA_CERTIFICATE),
    ("CARGO_HTTP_CAINFO", GUEST_CA_CERTIFICATE),
    ("PIP_DISABLE_PIP_VERSION_CHECK", "1"),
    ("PIP_BREAK_SYSTEM_PACKAGES", "1"),
    ("npm_config_audit", "false"),
    ("npm_config_fund", "false"),
    ("npm_config_update_notifier", "false"),
];

pub type InstallGatewayFactory =
    dyn Fn(&[String], &[String]) -> Result<Arc<dyn SessionGateway>> + Send + Sync;
pub(crate) type InstallEgressLog = dyn Fn(&str) + Send + Sync;

pub fn registry_environment() -> impl Iterator<Item = (OsString, OsString)> {
    REGISTRY_ENVIRONMENT.into_iter().map(|(name, value)| (name.into(), value.into()))
}

pub fn build_environment() -> impl Iterator<Item = (OsString, OsString)> {
    registry_environment().chain([(MIRROR_PROXY.into(), GUEST_EGRESS_BASE_URL.into())])
}

struct InstallPeer {
    session_id: MicroVmSessionId,
    nonce: [u8; HOST_NONCE_BYTES],
    gateway: Arc<dyn SessionGateway>,
    transport: Arc<NativeGuestTransport>,
    send_lock: Mutex<()>,
    sequence: AtomicU64,
    stopped_tx: watch::Sender<bool>,
    log: Box<InstallEgressLog>,
}

impl EgressPeer for InstallPeer {
    fn session_id(&self) -> &MicroVmSessionId {
        &self.session_id
    }

    fn nonce(&self) -> &[u8; HOST_NONCE_BYTES] {
        &self.nonce
    }

    fn egress_revision(&self) -> u64 {
        INSTALL_EGRESS_REVISION
    }

    fn gateway(&self) -> &dyn SessionGateway {
        self.gateway.as_ref()
    }

    fn transport(&self) -> Arc<dyn GuestTransport> {
        self.transport.clone()
    }

    fn egress_send_lock(&self) -> &Mutex<()> {
        &self.send_lock
    }

    fn next_sequence(&self) -> Result<u64> {
        advance_sequence(&self.sequence, &self.session_id)
    }

    fn stopping(&self) -> bool {
        *self.stopped_tx.borrow()
    }

    fn stopped(&self) -> watch::Receiver<bool> {
        self.stopped_tx.subscribe()
    }

    fn emit_egress<'a>(
        &'a self,
        decision: GatewayEgressDecision,
        _flow: &'a EgressFlow,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(async move {
            if let GatewayEgressVerdict::Denied(reason) = decision.verdict {
                let host = decision.host.as_str();
                (self.log)(&refused_connection(host, reason));
            }
            Ok(true)
        })
    }
}

pub fn refused_connection(host: &str, reason: EgressDenyReason) -> String {
    let why = refusal_words(reason);
    format!("gitvane: connection to {host} refused: {why}\n")
}

fn refusal_words(reason: EgressDenyReason) -> &'static str {
    match reason {
        EgressDenyReason::HostNotAllowed | EgressDenyReason::KnownHostBlocked => {
            "this host is not allowed for this preview"
        }
        EgressDenyReason::AddressForbidden => "this host has no public address",
        EgressDenyReason::RedirectNotAllowed => "it redirects to a host that is not allowed",
        EgressDenyReason::TransportFailed
        | EgressDenyReason::SocketStalled
        | EgressDenyReason::ResolutionTimedOut => "this host could not be reached",
        _ => "the preview network rules do not permit this request",
    }
}

pub(crate) struct InstallEgress(Arc<InstallPeer>);

impl InstallEgress {
    pub(crate) fn start(
        backend: &BackendHandle,
        session_id: &MicroVmSessionId,
        gateway: Arc<dyn SessionGateway>,
        log: Box<InstallEgressLog>,
    ) -> Result<Self> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| failed(MicroVmStage::Egress, session_id))?;
        let mut nonce = [0; HOST_NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|_| failed(MicroVmStage::Egress, session_id))?;
        let capability = gateway.issue(session_id, &nonce, INSTALL_EGRESS_REVISION, None)?;
        let transport = Arc::new(NativeGuestTransport::new());
        transport.start_egress(backend, session_id, nonce, &capability)?;
        let (stopped_tx, _) = watch::channel(false);
        let peer = Arc::new(InstallPeer {
            session_id: session_id.clone(),
            nonce,
            gateway,
            transport,
            send_lock: Mutex::new(()),
            sequence: AtomicU64::new(OUTPUT_SEQUENCE_START),
            stopped_tx,
            log,
        });
        runtime.spawn(serve_install(Arc::clone(&peer)));
        Ok(Self(peer))
    }

    pub(crate) fn finish(self) -> Result<()> {
        self.0.stopped_tx.send_replace(true);
        let revoked = self.0.gateway.revoke(&self.0.session_id);
        self.0.transport.close(&self.0.session_id).and(revoked)
    }
}

impl Drop for InstallEgress {
    fn drop(&mut self) {
        self.0.stopped_tx.send_replace(true);
    }
}

async fn serve_install(peer: Arc<InstallPeer>) {
    if let Err(error) = relay_install_requests(&peer).await
        && !peer.stopping()
    {
        let error = match peer.transport.close(&peer.session_id) {
            Ok(()) => error,
            Err(cleanup) => error.with_cleanup(cleanup),
        };
        (peer.log)(&format!("gitvane: package network closed ({error})\n"));
    }
}

async fn relay_install_requests(peer: &Arc<InstallPeer>) -> Result<()> {
    let mut stopped = peer.stopped();
    let mut validator = GuestFrameValidator::new(peer.session_id.clone(), peer.nonce);
    let mut flows: BTreeMap<u64, Arc<EgressFlow>> = BTreeMap::new();
    let mut requests = tokio::task::JoinSet::new();
    let mut uploads = tokio::task::JoinSet::new();
    let retired_upgrades = VecDeque::new();
    while !peer.stopping() {
        tokio::select! {
            biased;
            changed = stopped.changed() => {
                changed.map_err(|_| failed(MicroVmStage::Egress, &peer.session_id))?;
            }
            Some(finished) = requests.join_next() => {
                let (request_id, delivered): (u64, Result<()>) =
                    finished.map_err(|error| egress_join_error(Some(error)))?;
                flows.remove(&request_id);
                delivered?;
            }
            Some(finished) = uploads.join_next() => {
                finished.map_err(|error| egress_join_error(Some(error)))??;
            }
            frame = peer.transport.next() => {
                let frame = frame?;
                validator.accept(&frame)?;
                if frame.channel() != GuestChannel::Egress {
                    return Err(refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol));
                }
                if frame.payload().first() != Some(&EGRESS_REQUEST) {
                    let payload = frame.payload();
                    accept_egress_control(
                        peer, &mut flows, &retired_upgrades, &mut uploads, payload,
                    )?;
                    continue;
                }
                if requests.len() == MAX_INSTALL_EGRESS_REQUESTS {
                    return Err(refused(MicroVmStage::Egress, MicroVmRefusal::EgressSocketStalled));
                }
                let request_id = frame.sequence();
                let credits = egress_initial_credit(frame.payload())?;
                let flow = Arc::new(EgressFlow::new(credits, None));
                flows.insert(request_id, Arc::clone(&flow));
                let request_peer = Arc::clone(peer);
                requests.spawn(async move {
                    (request_id, accept_egress(&request_peer, frame, StagedBody::default(), &flow).await)
                });
            }
        }
    }
    Ok(())
}
