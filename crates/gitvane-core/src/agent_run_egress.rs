use agents::microvm::session::{
    GatewayEgressDecision, GatewayEgressMethod, GatewayEgressOutcome, GatewayEgressRequest,
    GatewayEgressResponse, GatewayEgressVerdict, GatewayFuture, SessionGateway,
};
use providers::egress::{
    CredentialAttachment, EgressDecision, EgressMethod, EgressPolicy, EgressRefusal, EgressRequest,
    EgressService, Gateway, GatewayCapability, HttpTransport, NoCredentials, PinnedHttpsTransport,
    ProfileCredentials, Resolver, SystemResolver,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::{EgressDenyReason, EgressHost};
use shared_types::provider::ProviderProfile;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const SESSION_NONCE_BYTES: usize = 32;
const INVALID_EVENT_HOST: &str = "<invalid>";

struct SessionCapability {
    gateway: Gateway,
    nonce: [u8; SESSION_NONCE_BYTES],
    revision: u64,
    revoked: bool,
}

pub struct ProviderSessionGateway {
    sessions: Mutex<HashMap<MicroVmSessionId, SessionCapability>>,
    service: EgressService,
    credentials: Arc<dyn CredentialAttachment>,
    resolver: Arc<dyn Resolver + Send + Sync>,
    transport: Arc<dyn HttpTransport>,
}

impl ProviderSessionGateway {
    pub fn new() -> Self {
        Self::with_components(
            EgressPolicy::new(Vec::new()),
            Arc::new(NoCredentials),
            Arc::new(SystemResolver),
            Arc::new(PinnedHttpsTransport),
        )
    }

    pub fn configured(profiles: &[ProviderProfile]) -> Result<Self> {
        let (policy, credentials) = ProfileCredentials::from_profiles(profiles)?;
        Ok(Self::with_components(
            policy,
            Arc::new(credentials),
            Arc::new(SystemResolver),
            Arc::new(PinnedHttpsTransport),
        ))
    }

    pub fn with_components(
        policy: EgressPolicy,
        credentials: Arc<dyn CredentialAttachment>,
        resolver: Arc<dyn Resolver + Send + Sync>,
        transport: Arc<dyn HttpTransport>,
    ) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            service: EgressService::new(policy),
            credentials,
            resolver,
            transport,
        }
    }

    pub fn open(
        &self,
        session: &MicroVmSessionId,
        nonce: &[u8],
        revision: u64,
        capability: &[u8],
    ) -> Result<()> {
        let mut sessions = self.sessions.lock().map_err(|_| denied())?;
        let record = sessions.get_mut(session).ok_or_else(denied)?;
        if record.revoked || nonce != record.nonce.as_slice() || revision != record.revision {
            return Err(denied());
        }
        let capability = GatewayCapability::try_from(capability)?;
        let channel = record.gateway.open(session, &capability)?;
        channel.require_active(&mut record.gateway)
    }
}

impl Default for ProviderSessionGateway {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionGateway for ProviderSessionGateway {
    fn issue(&self, session: &MicroVmSessionId, nonce: &[u8], revision: u64) -> Result<Vec<u8>> {
        let nonce: [u8; SESSION_NONCE_BYTES] = nonce.try_into().map_err(|_| denied())?;
        if revision == 0 {
            return Err(denied());
        }
        let mut sessions = self.sessions.lock().map_err(|_| denied())?;
        if sessions.contains_key(session) {
            return Err(denied());
        }
        let (mut gateway, capability) = Gateway::new(session.clone())?;
        let _channel = gateway.open(session, &capability)?;
        let bytes = capability.as_bytes().to_vec();
        sessions.insert(
            session.clone(),
            SessionCapability { gateway, nonce, revision, revoked: false },
        );
        Ok(bytes)
    }

    fn revoke(&self, session: &MicroVmSessionId) -> Result<()> {
        let mut sessions = self.sessions.lock().map_err(|_| denied())?;
        let record = sessions.get_mut(session).ok_or_else(denied)?;
        if record.revoked {
            return Err(denied());
        }
        record.gateway.revoke();
        record.revoked = true;
        Ok(())
    }

    fn request(
        &self,
        session: MicroVmSessionId,
        nonce: [u8; SESSION_NONCE_BYTES],
        revision: u64,
        request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        Box::pin(async move {
            if self.open(&session, &nonce, revision, &request.capability).is_err() {
                return Ok(GatewayEgressOutcome {
                    decisions: vec![GatewayEgressDecision {
                        host: event_host(&request.url)?,
                        verdict: GatewayEgressVerdict::Denied(EgressDenyReason::InvalidRequest),
                    }],
                    response: Err(denied()),
                });
            }
            let method = match request.method {
                GatewayEgressMethod::Get => EgressMethod::Get,
                GatewayEgressMethod::Post => EgressMethod::Post,
            };
            let exchange = self
                .service
                .execute(
                    session,
                    EgressRequest { url: request.url, method },
                    &request.body,
                    self.resolver.as_ref(),
                    self.transport.as_ref(),
                    self.credentials.as_ref(),
                )
                .await?;
            let decisions = exchange
                .decisions
                .into_iter()
                .map(|event| {
                    let verdict = match event.decision {
                        EgressDecision::Allowed => GatewayEgressVerdict::Allowed,
                        EgressDecision::ConnectFailed => {
                            GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed)
                        }
                        EgressDecision::Refused(reason) => {
                            GatewayEgressVerdict::Denied(deny_reason(reason))
                        }
                    };
                    Ok(GatewayEgressDecision { host: EgressHost::try_from(event.host)?, verdict })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(GatewayEgressOutcome {
                decisions,
                response: exchange.response.map(|response| GatewayEgressResponse {
                    status: response.status,
                    body: response.body,
                }),
            })
        })
    }
}

fn event_host(raw: &str) -> Result<EgressHost> {
    let host = match url::Url::parse(raw) {
        Ok(url) => match url.host_str() {
            Some(host) if EgressHost::try_from(host.to_owned()).is_ok() => host.to_owned(),
            _ => INVALID_EVENT_HOST.to_owned(),
        },
        Err(_) => INVALID_EVENT_HOST.to_owned(),
    };
    EgressHost::try_from(host)
}

fn deny_reason(reason: EgressRefusal) -> EgressDenyReason {
    match reason {
        EgressRefusal::HostNotAllowed => EgressDenyReason::HostNotAllowed,
        EgressRefusal::AddressForbidden => EgressDenyReason::AddressForbidden,
        EgressRefusal::RedirectNotAllowed => EgressDenyReason::RedirectNotAllowed,
        EgressRefusal::ResolutionChanged => EgressDenyReason::ResolutionChanged,
        EgressRefusal::CredentialUnavailable => EgressDenyReason::CredentialUnavailable,
        EgressRefusal::WrongSession
        | EgressRefusal::WrongNonce
        | EgressRefusal::InvalidRequest
        | EgressRefusal::Revoked
        | EgressRefusal::WrongCapability => EgressDenyReason::InvalidRequest,
    }
}

fn denied() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Egress, reason: MicroVmRefusal::EgressDenied }
}
