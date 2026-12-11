use crate::credential_store;
use git_engine::{
    MAX_TEAM_DOCUMENT_BYTES, MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH,
    validated_team_document_identifier,
};
use iroh::endpoint::{Connection, Incoming, VarInt, presets::Minimal};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey};
use shared_errors::{Error, Result, TeamDocumentRejection, TransportCause};
use std::collections::HashSet;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

const ALPN: &[u8] = b"gitvane/team-document/1";
const SECRET_SERVICE: &str = "gitvane-team-document-iroh";
const SECRET_ACCOUNT: &str = "device";
const SECRET_INVALID: &str = "stored team document device key is invalid";
const PEER_INVALID: &str = "team document peer id is invalid";
const LOCAL_HOST: &str = "local team document endpoint";
const CLOSE_DONE: u32 = 0;
const CLOSE_REFUSED: u32 = 1;
const CLOSE_REASON_DONE: &[u8] = b"done";
const CLOSE_REASON_REFUSED: &[u8] = b"untrusted peer";
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CONCURRENT_EXCHANGES: usize = 8;
const MAX_REQUEST_BYTES: usize = 1 + MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH + MAX_TEAM_DOCUMENT_BYTES;

pub trait TeamDocumentReplica: Send + Sync + 'static {
    fn converge(
        &self,
        document: String,
        remote: Option<Vec<u8>>,
    ) -> impl Future<Output = Result<Vec<u8>>> + Send;
}

pub struct TeamDocumentPeers {
    trusted: HashSet<EndpointId>,
}

impl TeamDocumentPeers {
    pub fn new<'a>(trusted: impl IntoIterator<Item = &'a str>) -> Result<Self> {
        let trusted = trusted.into_iter().map(parse_peer).collect::<Result<_>>()?;
        Ok(Self { trusted })
    }

    fn require(&self, peer: &EndpointId) -> Result<()> {
        if self.trusted.contains(peer) {
            Ok(())
        } else {
            Err(rejected(TeamDocumentRejection::UntrustedPeer))
        }
    }
}

pub fn parse_peer(peer: &str) -> Result<EndpointId> {
    peer.parse().map_err(|_| Error::Validation { reason: PEER_INVALID.to_owned() })
}

pub struct TeamDocumentEndpoint {
    endpoint: Endpoint,
}

impl TeamDocumentEndpoint {
    pub async fn bind() -> Result<Self> {
        let endpoint = Endpoint::builder(Minimal)
            .secret_key(device_secret()?)
            .alpns(vec![ALPN.to_vec()])
            .relay_mode(RelayMode::Disabled)
            .bind()
            .await
            .map_err(|_| transport(LOCAL_HOST, TransportCause::Other))?;
        Ok(Self { endpoint })
    }

    pub fn id(&self) -> String {
        self.endpoint.id().to_string()
    }

    pub fn bound_sockets(&self) -> Vec<SocketAddr> {
        self.endpoint.bound_sockets()
    }

    pub async fn sync_with<R: TeamDocumentReplica>(
        &self,
        replica: &R,
        peers: &TeamDocumentPeers,
        document: &str,
        peer: &str,
        address: SocketAddr,
    ) -> Result<()> {
        validated_team_document_identifier(document)?;
        let peer = parse_peer(peer)?;
        peers.require(&peer)?;
        let request =
            encode_request(document, &replica.converge(document.to_owned(), None).await?)?;
        let target = EndpointAddr::new(peer).with_ip_addr(address);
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
            let response =
                recv.read_to_end(MAX_TEAM_DOCUMENT_BYTES).await.map_err(|_| protocol())?;
            connection.close(VarInt::from_u32(CLOSE_DONE), CLOSE_REASON_DONE);
            Ok::<_, Error>(response)
        })
        .await
        .map_err(|_| transport(&host, TransportCause::TimedOut))??;
        replica.converge(document.to_owned(), Some(response)).await?;
        Ok(())
    }

    pub async fn serve<R: TeamDocumentReplica>(
        &self,
        replica: Arc<R>,
        peers: Arc<TeamDocumentPeers>,
    ) -> Result<()> {
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_EXCHANGES));
        while let Some(incoming) = self.endpoint.accept().await {
            let permit = Arc::clone(&permits)
                .acquire_owned()
                .await
                .map_err(|_| transport(LOCAL_HOST, TransportCause::Other))?;
            let replica = Arc::clone(&replica);
            let peers = Arc::clone(&peers);
            tokio::spawn(async move {
                if let Err(error) = answer(incoming, replica.as_ref(), &peers).await {
                    tracing::warn!(%error, "team document peer exchange failed");
                }
                drop(permit);
            });
        }
        Ok(())
    }
}

async fn answer<R: TeamDocumentReplica>(
    incoming: Incoming,
    replica: &R,
    peers: &TeamDocumentPeers,
) -> Result<()> {
    let connection: Connection = incoming
        .accept()
        .map_err(|_| transport(LOCAL_HOST, TransportCause::Protocol))?
        .await
        .map_err(|_| transport(LOCAL_HOST, TransportCause::Protocol))?;
    let remote = connection.remote_id();
    if let Err(error) = peers.require(&remote) {
        connection.close(VarInt::from_u32(CLOSE_REFUSED), CLOSE_REASON_REFUSED);
        return Err(error);
    }
    let host = remote.to_string();
    tokio::time::timeout(EXCHANGE_TIMEOUT, async {
        let protocol = || transport(&host, TransportCause::Protocol);
        let (mut send, mut recv) = connection.accept_bi().await.map_err(|_| protocol())?;
        let request = recv.read_to_end(MAX_REQUEST_BYTES).await.map_err(|_| protocol())?;
        let (document, remote_bytes) = decode_request(&request)?;
        let merged = replica.converge(document, Some(remote_bytes)).await?;
        send.write_all(&merged).await.map_err(|_| protocol())?;
        send.finish().map_err(|_| protocol())?;
        connection.closed().await;
        Ok::<_, Error>(())
    })
    .await
    .map_err(|_| transport(&host, TransportCause::TimedOut))?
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

fn device_secret() -> Result<SecretKey> {
    match credential_store::read(SECRET_SERVICE, SECRET_ACCOUNT)? {
        Some(bytes) => SecretKey::try_from(bytes.as_slice())
            .map_err(|_| Error::Validation { reason: SECRET_INVALID.to_owned() }),
        None => {
            let secret = SecretKey::generate();
            credential_store::write(SECRET_SERVICE, SECRET_ACCOUNT, &secret.to_bytes())?;
            Ok(secret)
        }
    }
}

fn rejected(reason: TeamDocumentRejection) -> Error {
    Error::TeamDocument { reason }
}

fn transport(host: &str, cause: TransportCause) -> Error {
    Error::Transport { host: host.to_owned(), username: None, cause }
}
