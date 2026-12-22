use std::net::SocketAddr;
use std::str::FromStr;
use std::time::Duration;

use iroh::endpoint::{
    ConnectError, ConnectingError, Connection, ConnectionError, IdleTimeout, QuicTransportConfig,
    VarInt, presets::Minimal,
};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMap, RelayMode, RelayUrl, SecretKey};
use serde::{Deserialize, Serialize};
use shared_errors::{CompanionRejection, Error, Result, TransportCause};
use shared_types::companion::COMPANION_ALPN;
use team_docs::DeviceId;

const LOST_AFTER_MS: u32 = 5_000;
const KEEP_ALIVE_MS: u32 = 1_000;
const IDLE_TIMEOUT_MS: u32 = LOST_AFTER_MS - KEEP_ALIVE_MS;
const KEEP_ALIVE: Duration = Duration::from_millis(KEEP_ALIVE_MS as u64);
pub(crate) const LOST_AFTER: Duration = Duration::from_millis(LOST_AFTER_MS as u64);
const CLOSE_DONE: u32 = 0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedHost {
    pub node: String,
    pub name: String,
    pub relay: Option<String>,
    pub addresses: Vec<SocketAddr>,
}

pub(crate) struct Route {
    address: EndpointAddr,
    relay: RelayMode,
    pub(crate) fingerprint: String,
}

impl Route {
    pub(crate) fn new(host: &PairedHost) -> Result<Self> {
        let invalid = || rejected(CompanionRejection::LinkInvalid);
        let device = DeviceId::from_hex(&host.node).map_err(|_| invalid())?;
        let node = EndpointId::from_bytes(device.as_bytes()).map_err(|_| invalid())?;
        let relay =
            host.relay.as_deref().map(RelayUrl::from_str).transpose().map_err(|_| invalid())?;
        if relay.is_none() && host.addresses.is_empty() {
            return Err(rejected(CompanionRejection::NoAddress));
        }
        let direct = host
            .addresses
            .iter()
            .fold(EndpointAddr::new(node), |address, direct| address.with_ip_addr(*direct));
        let (address, relay) = match relay {
            Some(url) => {
                (direct.with_relay_url(url.clone()), RelayMode::Custom(RelayMap::from(url)))
            }
            None => (direct, RelayMode::Disabled),
        };
        Ok(Self { address, relay, fingerprint: device.fingerprint() })
    }

    pub(crate) async fn bind(&self, secret: &SecretKey) -> Result<Endpoint> {
        let transport = QuicTransportConfig::builder()
            .max_concurrent_bidi_streams(VarInt::from_u32(0))
            .max_concurrent_uni_streams(VarInt::from_u32(0))
            .keep_alive_interval(KEEP_ALIVE)
            .default_path_keep_alive_interval(KEEP_ALIVE)
            .max_idle_timeout(Some(IdleTimeout::from(VarInt::from_u32(IDLE_TIMEOUT_MS))))
            .build();
        Endpoint::builder(Minimal)
            .transport_config(transport)
            .secret_key(secret.clone())
            .relay_mode(self.relay.clone())
            .bind()
            .await
            .map_err(|_| self.lost(TransportCause::Other))
    }

    pub(crate) async fn dial(&self, endpoint: &Endpoint) -> Result<Connection> {
        let dialing = endpoint.connect(self.address.clone(), COMPANION_ALPN);
        let connection = tokio::time::timeout(LOST_AFTER, dialing)
            .await
            .map_err(|_| self.lost(TransportCause::TimedOut))?
            .map_err(|error| self.lost(dial_cause(&error)))?;
        if connection.remote_id() != self.address.id {
            connection.close(VarInt::from_u32(CLOSE_DONE), &[]);
            return Err(self.lost(TransportCause::HostKey));
        }
        Ok(connection)
    }

    pub(crate) fn lost(&self, cause: TransportCause) -> Error {
        lost(&self.fingerprint, cause)
    }
}

fn dial_cause(error: &ConnectError) -> TransportCause {
    match error {
        ConnectError::Connection { source, .. }
        | ConnectError::Connecting {
            source: ConnectingError::ConnectionError { source, .. },
            ..
        } => match source {
            ConnectionError::TransportError(_) => TransportCause::HostKey,
            ConnectionError::TimedOut => TransportCause::TimedOut,
            _ => TransportCause::Unreachable,
        },
        _ => TransportCause::Unreachable,
    }
}

pub(crate) fn lost(host: &str, cause: TransportCause) -> Error {
    Error::Transport { host: host.to_owned(), username: None, cause }
}

pub(crate) fn rejected(reason: CompanionRejection) -> Error {
    Error::Companion { reason }
}
