use git_engine::{
    MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH, SkippedTeamDocumentRef, validated_team_document_identifier,
};
use iroh::endpoint::{Connection, Incoming, QuicTransportConfig, VarInt, presets::Minimal};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayConfig, RelayMap, RelayMode, RelayUrl, SecretKey,
    Watcher,
};
use shared_errors::{Error, Result, TeamDocumentRejection, TransportCause};
use shared_types::MAX_TEAM_DOCUMENT_BYTES;
use std::future::Future;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
pub use team_docs::{DeviceId, PresenceExchange};
use team_docs::{DeviceKey, MAX_PRESENCE_PAYLOAD_BYTES, rejected};
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore, mpsc, watch};

use crate::companion_iroh::{COMPANION_ALPN, CompanionGate, CompanionService};
use crate::gitvane_account::{RelayAnswer, RelayOrigin, ask_for_relay};
use crate::presence_links::PresenceLinks;

const ALPN: &[u8] = b"gitvane/team-document/2";
const PRESENCE_ALPN: &[u8] = b"gitvane/team-presence/1";
const LIVE_PRESENCE_ALPN: &[u8] = b"gitvane/space-presence/1";
const RESTING_ALPNS: [&[u8]; 3] = [ALPN, PRESENCE_ALPN, LIVE_PRESENCE_ALPN];
const LOCAL_HOST: &str = "local team document endpoint";
const RELAY_URL_INVALID: &str = "team document relay url is invalid";
pub const TEAM_RELAY_URL_ENV: &str = "GITVANE_TEAM_RELAY_URL";
const CLOSE_DONE: u32 = 0;
const CLOSE_REFUSED: u32 = 1;
const CLOSE_REASON_DONE: &[u8] = b"done";
const CLOSE_REASON_REFUSED: &[u8] = b"untrusted peer";
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONCURRENT_EXCHANGES: usize = 8;
const STATUS_MERGED: u8 = 0;
const STATUS_DECLINED: u8 = 1;
const STATUS_RETIRED: u8 = 2;
const MAX_RESPONSE_BYTES: usize = 1 + MAX_TEAM_DOCUMENT_BYTES;
const MAX_PENDING_HANDSHAKES: usize = 64;
const EXCHANGE_FAILURE_QUEUE: usize = 32;
const UNADMITTED_BIDIRECTIONAL_STREAMS: u32 = 1;
const RECEIVE_WINDOW_BYTES: u32 = 1024 * 1024;
const ROUTE_ATTEMPTS: usize = 20;
const ROUTE_POLL: Duration = Duration::from_millis(100);
const MAX_REQUEST_BYTES: usize = 1 + MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH + MAX_TEAM_DOCUMENT_BYTES;
const MAX_PRESENCE_REQUEST_BYTES: usize =
    1 + MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH + MAX_PRESENCE_PAYLOAD_BYTES;

pub use git_engine::Converged;

pub trait TeamDocumentReplica: Send + Sync + 'static {
    fn converge(
        &self,
        document: String,
        requester: DeviceId,
        remote: Option<Vec<u8>>,
    ) -> impl Future<Output = Result<Converged>> + Send;

    fn trusted_devices(&self) -> impl Future<Output = Result<Vec<String>>> + Send;
}

fn device_of(endpoint: &EndpointId) -> String {
    DeviceId::from_bytes(*endpoint.as_bytes()).to_hex()
}

async fn require_trusted(
    devices: impl Future<Output = Result<Vec<String>>>,
    peer: &EndpointId,
) -> Result<()> {
    if devices.await?.contains(&device_of(peer)) {
        Ok(())
    } else {
        Err(rejected(TeamDocumentRejection::UntrustedPeer))
    }
}

pub struct PeerSyncOutcome {
    pub peer: DeviceId,
    pub result: Result<Vec<SkippedTeamDocumentRef>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointStatus {
    pub fingerprint: String,
    pub relays: Vec<(String, bool)>,
    pub addresses: Vec<SocketAddr>,
    pub relay_missing: Option<RelayMissing>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayMissing {
    NotOffered,
    Unreachable,
}

#[derive(Clone)]
enum RelayRoute {
    Unused,
    Asking,
    Used(RelayUrl),
    Missing(RelayMissing),
}

fn relay_url(raw: &str) -> Result<RelayUrl> {
    RelayUrl::from_str(raw).map_err(|_| Error::Validation { reason: RELAY_URL_INVALID.to_owned() })
}

pub struct TeamDocumentEndpoint {
    endpoint: Endpoint,
    relay: watch::Sender<RelayRoute>,
    failures: mpsc::Sender<Error>,
    failed: Mutex<mpsc::Receiver<Error>>,
    links: Arc<PresenceLinks>,
    companion: Arc<OnceLock<CompanionGate>>,
}

impl TeamDocumentEndpoint {
    pub async fn bind(key: &DeviceKey, relay: Option<&str>) -> Result<Self> {
        match relay.map(relay_url).transpose()? {
            Some(url) => {
                let mode = RelayMode::Custom(RelayMap::from(url.clone()));
                Self::bound(key, mode, RelayRoute::Used(url)).await
            }
            None => Self::bound(key, RelayMode::Disabled, RelayRoute::Unused).await,
        }
    }

    pub async fn bind_offering(key: &DeviceKey, account: &str) -> Result<Self> {
        let origin = RelayOrigin::parse(account)?;
        let url = relay_url(account)?;
        let mode = RelayMode::Custom(RelayMap::empty());
        let bound = Self::bound(key, mode, RelayRoute::Asking).await?;
        let (endpoint, relay) = (bound.endpoint.clone(), bound.relay.clone());
        let failures = bound.failures.clone();
        tokio::spawn(async move {
            let route = match ask_for_relay(&origin).await {
                Ok(RelayAnswer::Offered) => {
                    let config = Arc::new(RelayConfig::from(url.clone()));
                    endpoint.insert_relay(url.clone(), config).await;
                    RelayRoute::Used(url)
                }
                Ok(RelayAnswer::NotOffered) => RelayRoute::Missing(RelayMissing::NotOffered),
                Ok(RelayAnswer::Unreachable) => RelayRoute::Missing(RelayMissing::Unreachable),
                Err(error) => {
                    if failures.try_send(error).is_err() {
                        tracing::warn!("team document exchange failure queue is full");
                    }
                    RelayRoute::Missing(RelayMissing::Unreachable)
                }
            };
            relay.send_replace(route);
        });
        Ok(bound)
    }

    async fn bound(key: &DeviceKey, relay_mode: RelayMode, route: RelayRoute) -> Result<Self> {
        let transport_config = QuicTransportConfig::builder()
            .max_concurrent_bidi_streams(VarInt::from_u32(UNADMITTED_BIDIRECTIONAL_STREAMS))
            .max_concurrent_uni_streams(VarInt::from_u32(0))
            .receive_window(VarInt::from_u32(RECEIVE_WINDOW_BYTES))
            .build();
        let endpoint = Endpoint::builder(Minimal)
            .transport_config(transport_config)
            .secret_key(SecretKey::from_bytes(key.secret_bytes()))
            .alpns(RESTING_ALPNS.map(<[u8]>::to_vec).into())
            .relay_mode(relay_mode)
            .bind()
            .await
            .map_err(|_| transport(LOCAL_HOST, TransportCause::Other))?;
        let (failures, failed) = mpsc::channel(EXCHANGE_FAILURE_QUEUE);
        Ok(Self {
            endpoint,
            relay: watch::Sender::new(route),
            failures,
            failed: Mutex::new(failed),
            links: Arc::new(PresenceLinks::new(key.device_id())),
            companion: Arc::default(),
        })
    }

    pub async fn accept_companions(&self, service: Arc<dyn CompanionService>) {
        let resting = RESTING_ALPNS.map(<[u8]>::to_vec).into();
        let gate = self.companion.get_or_init(|| CompanionGate::new(service, resting));
        gate.listen(&self.endpoint).await;
    }

    pub async fn rest_companions(&self) -> Result<()> {
        match self.companion.get() {
            Some(gate) => gate.rest(&self.endpoint).await,
            None => Ok(()),
        }
    }

    pub async fn serve_companions(&self, service: Arc<dyn CompanionService>) -> Result<()> {
        let resting = vec![COMPANION_ALPN.to_vec()];
        let gate = self.companion.get_or_init(|| CompanionGate::new(service, resting));
        gate.listen(&self.endpoint).await;
        self.accept_loop(|incoming, _, handshake| async move {
            let connected = tokio::time::timeout(HANDSHAKE_TIMEOUT, connect(incoming)).await;
            drop(handshake);
            connected.map_err(|_| transport(LOCAL_HOST, TransportCause::TimedOut))?.map(Some)
        })
        .await
    }

    pub fn status(&self) -> EndpointStatus {
        EndpointStatus {
            fingerprint: DeviceId::from_bytes(*self.endpoint.id().as_bytes()).fingerprint(),
            relays: self
                .endpoint
                .home_relay_status()
                .get()
                .iter()
                .map(|relay| (relay.url().to_string(), relay.is_connected()))
                .collect(),
            addresses: self.endpoint.addr().ip_addrs().copied().collect(),
            relay_missing: match *self.relay.borrow() {
                RelayRoute::Missing(missing) => Some(missing),
                RelayRoute::Unused | RelayRoute::Asking | RelayRoute::Used(_) => None,
            },
        }
    }

    pub async fn companion_routes(&self) -> (Option<String>, Vec<SocketAddr>) {
        self.relay_settled().await;
        let mut addresses = Vec::new();
        for _ in 0..ROUTE_ATTEMPTS {
            addresses = self.endpoint.addr().ip_addrs().copied().collect();
            if !addresses.is_empty() {
                break;
            }
            tokio::time::sleep(ROUTE_POLL).await;
        }
        (self.relay().map(|url| url.to_string()), addresses)
    }

    pub fn id(&self) -> String {
        self.endpoint.id().to_string()
    }

    pub fn bound_sockets(&self) -> Vec<SocketAddr> {
        self.endpoint.bound_sockets()
    }

    pub fn has_relay(&self) -> bool {
        self.relay().is_some()
    }

    fn relay(&self) -> Option<RelayUrl> {
        match &*self.relay.borrow() {
            RelayRoute::Used(url) => Some(url.clone()),
            RelayRoute::Unused | RelayRoute::Asking | RelayRoute::Missing(_) => None,
        }
    }

    pub async fn relay_settled(&self) {
        let mut route = self.relay.subscribe();
        if route.wait_for(|route| !matches!(route, RelayRoute::Asking)).await.is_err() {
            tracing::debug!("team relay question ended without an answer");
        }
    }

    fn waits_on_dead_relay(&self, addresses: &[SocketAddr]) -> bool {
        addresses.is_empty()
            && self.has_relay()
            && !self.endpoint.home_relay_status().get().iter().any(|relay| relay.is_connected())
    }

    pub fn report_relay_failure(&self, error: Error) {
        tracing::warn!(%error, "team relay is unavailable, connecting directly");
        if self.failures.try_send(error).is_err() {
            tracing::warn!("team document exchange failure queue is full");
        }
    }

    fn target(&self, peer: EndpointId, addresses: &[SocketAddr]) -> EndpointAddr {
        let mut target = EndpointAddr::new(peer);
        if let Some(relay) = self.relay() {
            target = target.with_relay_url(relay);
        }
        for address in addresses {
            target = target.with_ip_addr(*address);
        }
        target
    }

    pub fn presence_links(&self) -> &PresenceLinks {
        &self.links
    }

    pub async fn link_presence<P: PresenceExchange>(
        &self,
        presence: &P,
        peer: DeviceId,
        addresses: &[SocketAddr],
    ) -> Result<()> {
        let untrusted = || rejected(TeamDocumentRejection::UntrustedPeer);
        if !presence.admits(&peer)? {
            return Err(untrusted());
        }
        let endpoint = EndpointId::from_bytes(peer.as_bytes()).map_err(|_| untrusted())?;
        let connecting =
            self.endpoint.connect(self.target(endpoint, addresses), LIVE_PRESENCE_ALPN);
        let connection = tokio::time::timeout(HANDSHAKE_TIMEOUT, connecting)
            .await
            .map_err(|_| transport(&peer.to_hex(), TransportCause::TimedOut))?
            .map_err(|_| transport(&peer.to_hex(), TransportCause::Unreachable))?;
        self.links.hold(peer, connection, self.links.own(), presence).await
    }

    pub async fn exchange_presence<P: PresenceExchange>(
        &self,
        presence: &P,
        document: &str,
        peer: &DeviceId,
        addresses: &[SocketAddr],
    ) -> Result<()> {
        validated_team_document_identifier(document)?;
        let endpoint = EndpointId::from_bytes(peer.as_bytes())
            .map_err(|_| rejected(TeamDocumentRejection::UntrustedPeer))?;
        require_trusted(std::future::ready(presence.trusted_devices()), &endpoint).await?;
        let Some(payload) = presence.outgoing(document)? else {
            return Ok(());
        };
        if self.waits_on_dead_relay(addresses) {
            return Err(transport(&endpoint.to_string(), TransportCause::Unreachable));
        }
        let request = encode_request(document, &payload)?;
        let target = self.target(endpoint, addresses);
        let host = endpoint.to_string();
        let response = tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let connection = self
                .endpoint
                .connect(target, PRESENCE_ALPN)
                .await
                .map_err(|_| transport(&host, TransportCause::Unreachable))?;
            let protocol = || transport(&host, TransportCause::Protocol);
            let (mut send, mut recv) = connection.open_bi().await.map_err(|_| protocol())?;
            send.write_all(&request).await.map_err(|_| protocol())?;
            send.finish().map_err(|_| protocol())?;
            let response =
                recv.read_to_end(MAX_PRESENCE_PAYLOAD_BYTES).await.map_err(|_| protocol())?;
            connection.close(VarInt::from_u32(CLOSE_DONE), CLOSE_REASON_DONE);
            Ok::<_, Error>(response)
        })
        .await
        .map_err(|_| transport(&host, TransportCause::TimedOut))??;
        presence.receive(document, peer, &response)
    }

    pub async fn sync_peers<R: TeamDocumentReplica>(
        &self,
        replica: &R,
        document: &str,
        peers: &[(DeviceId, Vec<SocketAddr>)],
    ) -> Vec<PeerSyncOutcome> {
        futures_util::future::join_all(peers.iter().map(|(peer, addresses)| async move {
            let result = self.sync_with(replica, document, peer, addresses).await;
            PeerSyncOutcome { peer: *peer, result }
        }))
        .await
    }

    pub async fn sync_with<R: TeamDocumentReplica>(
        &self,
        replica: &R,
        document: &str,
        peer: &DeviceId,
        addresses: &[SocketAddr],
    ) -> Result<Vec<SkippedTeamDocumentRef>> {
        validated_team_document_identifier(document)?;
        let requester = *peer;
        let peer = EndpointId::from_bytes(peer.as_bytes())
            .map_err(|_| rejected(TeamDocumentRejection::UntrustedPeer))?;
        require_trusted(replica.trusted_devices(), &peer).await?;
        if addresses.is_empty() {
            self.relay_settled().await;
        }
        if addresses.is_empty() && !self.has_relay() {
            return Err(rejected(TeamDocumentRejection::PeerAddressUnavailable));
        }
        let local = replica.converge(document.to_owned(), requester, None).await?;
        let request = encode_request(document, &local.snapshot)?;
        let target = self.target(peer, addresses);
        let host = peer.to_string();
        let response = tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let connection = self
                .endpoint
                .connect(target, ALPN)
                .await
                .map_err(|_| transport(&host, TransportCause::Unreachable))?;
            let protocol = || transport(&host, TransportCause::Protocol);
            let (mut send, mut recv) = connection.open_bi().await.map_err(|_| protocol())?;
            send.write_all(&request).await.map_err(|_| protocol())?;
            send.finish().map_err(|_| protocol())?;
            let response = recv.read_to_end(MAX_RESPONSE_BYTES).await.map_err(|_| protocol())?;
            connection.close(VarInt::from_u32(CLOSE_DONE), CLOSE_REASON_DONE);
            Ok::<_, Error>(response)
        })
        .await;
        let response = response.map_err(|_| transport(&host, TransportCause::TimedOut))??;
        let response = decode_response(response, &host)?;
        let mut skipped = local.skipped;
        for entry in replica.converge(document.to_owned(), requester, Some(response)).await?.skipped
        {
            if !skipped.contains(&entry) {
                skipped.push(entry);
            }
        }
        Ok(skipped)
    }

    pub async fn serve<R: TeamDocumentReplica, P: PresenceExchange>(
        &self,
        replica: Arc<R>,
        presence: Arc<P>,
    ) -> Result<()> {
        let links = Arc::clone(&self.links);
        self.accept_loop(move |incoming, permits, handshake| {
            let replica = Arc::clone(&replica);
            let presence = Arc::clone(&presence);
            let links = Arc::clone(&links);
            async move {
                let (replica, presence) = (replica.as_ref(), presence.as_ref());
                let admitted =
                    tokio::time::timeout(HANDSHAKE_TIMEOUT, admit(incoming, replica, presence))
                        .await;
                drop(handshake);
                let connection =
                    admitted.map_err(|_| transport(LOCAL_HOST, TransportCause::TimedOut))??;
                if connection.alpn() == COMPANION_ALPN {
                    return Ok(Some(connection));
                }
                if connection.alpn() == LIVE_PRESENCE_ALPN {
                    let peer = DeviceId::from_bytes(*connection.remote_id().as_bytes());
                    links.hold(peer, connection, peer, presence).await?;
                } else {
                    answer(connection, replica, presence, &permits).await?;
                }
                Ok(None)
            }
        })
        .await
    }

    async fn accept_loop<H, F>(&self, handler: H) -> Result<()>
    where
        H: Fn(Incoming, Arc<Semaphore>, OwnedSemaphorePermit) -> F,
        F: Future<Output = Result<Option<Connection>>> + Send + 'static,
    {
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_EXCHANGES));
        let handshakes = Arc::new(Semaphore::new(MAX_PENDING_HANDSHAKES));
        let failures = self.failures.clone();
        while let Some(incoming) = self.endpoint.accept().await {
            let Ok(handshake) = Arc::clone(&handshakes).try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            let exchange = handler(incoming, Arc::clone(&permits), handshake);
            let failures = failures.clone();
            let companion = Arc::clone(&self.companion);
            let endpoint = self.endpoint.clone();
            tokio::spawn(async move {
                match exchange.await {
                    Ok(None) => {}
                    Ok(Some(connection)) => match companion.get() {
                        Some(gate) => {
                            gate.serve(connection).await;
                            if let Err(error) = gate.rest(&endpoint).await {
                                tracing::warn!(code = error.code(), "companion listener failed");
                            }
                        }
                        None => refuse(&connection),
                    },
                    Err(error) => {
                        tracing::warn!(%error, "team document peer exchange failed");
                        if failures.try_send(error).is_err() {
                            tracing::warn!("team document exchange failure queue is full");
                        }
                    }
                }
            });
        }
        Ok(())
    }

    pub async fn drain_exchange_failures(&self) -> Vec<Error> {
        let mut failed = self.failed.lock().await;
        let mut drained = Vec::new();
        while let Ok(error) = failed.try_recv() {
            drained.push(error);
        }
        drained
    }

    pub async fn close(&self) {
        self.endpoint.close().await;
    }
}

fn refuse(connection: &Connection) {
    connection.close(VarInt::from_u32(CLOSE_REFUSED), CLOSE_REASON_REFUSED);
}

async fn connect(incoming: Incoming) -> Result<Connection> {
    incoming
        .accept()
        .map_err(|_| transport(LOCAL_HOST, TransportCause::Protocol))?
        .await
        .map_err(|_| transport(LOCAL_HOST, TransportCause::Protocol))
}

async fn admit<R: TeamDocumentReplica, P: PresenceExchange>(
    incoming: Incoming,
    replica: &R,
    presence: &P,
) -> Result<Connection> {
    let connection = connect(incoming).await?;
    if [LIVE_PRESENCE_ALPN, COMPANION_ALPN].contains(&connection.alpn()) {
        return Ok(connection);
    }
    let trusted = if connection.alpn() == PRESENCE_ALPN {
        require_trusted(std::future::ready(presence.trusted_devices()), &connection.remote_id())
            .await
    } else {
        require_trusted(replica.trusted_devices(), &connection.remote_id()).await
    };
    if let Err(error) = trusted {
        refuse(&connection);
        return Err(error);
    }
    Ok(connection)
}

async fn answer<R: TeamDocumentReplica, P: PresenceExchange>(
    connection: Connection,
    replica: &R,
    presence: &P,
    permits: &Semaphore,
) -> Result<()> {
    let host = connection.remote_id().to_string();
    let presence_exchange = connection.alpn() == PRESENCE_ALPN;
    tokio::time::timeout(EXCHANGE_TIMEOUT, async {
        let _permit =
            permits.acquire().await.map_err(|_| transport(&host, TransportCause::Other))?;
        let protocol = || transport(&host, TransportCause::Protocol);
        let (mut send, mut recv) = connection.accept_bi().await.map_err(|_| protocol())?;
        if presence_exchange {
            return presence_stream(&connection, &mut send, &mut recv, presence, &host).await;
        }
        let request = recv.read_to_end(MAX_REQUEST_BYTES).await.map_err(|_| protocol())?;
        let (document, remote_bytes) = decode_request(&request)?;
        let requester = DeviceId::from_bytes(*connection.remote_id().as_bytes());
        let reply = match replica.converge(document, requester, Some(remote_bytes)).await {
            Ok(merged) => {
                for skipped in &merged.skipped {
                    tracing::warn!(
                        ref_name = %skipped.ref_name,
                        reason = %skipped.reason,
                        "team document ref skipped"
                    );
                }
                let mut reply = Vec::with_capacity(1 + merged.snapshot.len());
                reply.push(STATUS_MERGED);
                reply.extend_from_slice(&merged.snapshot);
                reply
            }
            Err(Error::TeamDocument { reason: TeamDocumentRejection::DocumentMismatch }) => {
                vec![STATUS_DECLINED]
            }
            Err(Error::TeamDocument { reason: TeamDocumentRejection::GenerationRetired }) => {
                vec![STATUS_RETIRED]
            }
            Err(error) => return Err(error),
        };
        send.write_all(&reply).await.map_err(|_| protocol())?;
        send.finish().map_err(|_| protocol())?;
        connection.closed().await;
        Ok::<_, Error>(())
    })
    .await
    .map_err(|_| transport(&host, TransportCause::TimedOut))?
}

async fn presence_stream<P: PresenceExchange>(
    connection: &Connection,
    send: &mut iroh::endpoint::SendStream,
    recv: &mut iroh::endpoint::RecvStream,
    presence: &P,
    host: &str,
) -> Result<()> {
    let protocol = || transport(host, TransportCause::Protocol);
    let request = recv.read_to_end(MAX_PRESENCE_REQUEST_BYTES).await.map_err(|_| protocol())?;
    let (document, payload) = decode_request(&request)?;
    let from = DeviceId::from_bytes(*connection.remote_id().as_bytes());
    presence.receive(&document, &from, &payload)?;
    send.write_all(&presence.reply(&document)?).await.map_err(|_| protocol())?;
    send.finish().map_err(|_| protocol())?;
    connection.closed().await;
    Ok(())
}

fn decode_response(mut response: Vec<u8>, host: &str) -> Result<Vec<u8>> {
    match response.first().copied() {
        Some(STATUS_MERGED) => {
            response.remove(0);
            Ok(response)
        }
        Some(STATUS_DECLINED) => Err(rejected(TeamDocumentRejection::DocumentMismatch)),
        Some(STATUS_RETIRED) => Err(rejected(TeamDocumentRejection::GenerationRetired)),
        _ => Err(transport(host, TransportCause::Protocol)),
    }
}

fn encode_request(document: &str, snapshot: &[u8]) -> Result<Vec<u8>> {
    let length = u8::try_from(document.len())
        .map_err(|_| rejected(TeamDocumentRejection::MalformedPeerRequest))?;
    let mut request = Vec::with_capacity(1 + document.len() + snapshot.len());
    request.push(length);
    request.extend_from_slice(document.as_bytes());
    request.extend_from_slice(snapshot);
    Ok(request)
}

fn decode_request(request: &[u8]) -> Result<(String, Vec<u8>)> {
    let malformed = || rejected(TeamDocumentRejection::MalformedPeerRequest);
    let (length, rest) = request.split_first().ok_or_else(malformed)?;
    let length = usize::from(*length);
    if length > MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH || rest.len() < length {
        return Err(malformed());
    }
    let (document, snapshot) = rest.split_at(length);
    let document = std::str::from_utf8(document).map_err(|_| malformed())?;
    validated_team_document_identifier(document)?;
    Ok((document.to_owned(), snapshot.to_vec()))
}

fn transport(host: &str, cause: TransportCause) -> Error {
    Error::Transport { host: host.to_owned(), username: None, cause }
}
