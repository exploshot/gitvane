use agents::microvm::session::{
    GatewayEgressBody, GatewayEgressDecision, GatewayEgressMethod, GatewayEgressOutcome,
    GatewayEgressRequest, GatewayEgressResponse, GatewayEgressVerdict, GatewayFuture,
    SessionGateway,
};
use providers::egress::{
    AllowedHost, CredentialAttachment, EgressBody, EgressDecision, EgressMethod, EgressPolicy,
    EgressRefusal, EgressRequest, EgressService, Gateway, GatewayCapability, HttpTransport,
    NoCredentials, PinnedHttpsTransport, ProfileCredentials, Resolver, SystemResolver,
};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::AgentNetworkPolicy;
use shared_types::account_registry::AccountId;
use shared_types::microvm::{EgressDenyReason, EgressHost};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const SESSION_NONCE_BYTES: usize = 32;
const INVALID_EVENT_HOST: &str = "<invalid>";

struct SessionCapability {
    gateway: Gateway,
    nonce: [u8; SESSION_NONCE_BYTES],
    revision: u64,
    revoked: bool,
    egress: Arc<SessionEgress>,
    credentials: Arc<dyn CredentialAttachment>,
    model_hosts: Vec<&'static str>,
}

struct SessionEgress {
    service: EgressService,
    credentials: Arc<dyn CredentialAttachment>,
    unapproved_hosts: Vec<String>,
}

pub struct ProviderSessionGateway {
    sessions: Mutex<HashMap<MicroVmSessionId, SessionCapability>>,
    default_egress: Arc<SessionEgress>,
    profile_store: Option<Arc<store::SqlStore>>,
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

    pub fn configured(store: Arc<store::SqlStore>) -> Self {
        Self::configured_with_components(
            store,
            Arc::new(SystemResolver),
            Arc::new(PinnedHttpsTransport),
        )
    }

    pub fn configured_with_components(
        store: Arc<store::SqlStore>,
        resolver: Arc<dyn Resolver + Send + Sync>,
        transport: Arc<dyn HttpTransport>,
    ) -> Self {
        let mut gateway = Self::with_components(
            EgressPolicy::new(Vec::new()),
            Arc::new(NoCredentials),
            resolver,
            transport,
        );
        gateway.profile_store = Some(store);
        gateway
    }

    pub fn with_components(
        policy: EgressPolicy,
        credentials: Arc<dyn CredentialAttachment>,
        resolver: Arc<dyn Resolver + Send + Sync>,
        transport: Arc<dyn HttpTransport>,
    ) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            default_egress: Arc::new(SessionEgress {
                service: EgressService::new(policy),
                credentials,
                unapproved_hosts: Vec::new(),
            }),
            profile_store: None,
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
    fn issue(
        &self,
        session: &MicroVmSessionId,
        nonce: &[u8],
        revision: u64,
        account_id: Option<&AccountId>,
    ) -> Result<Vec<u8>> {
        let nonce: [u8; SESSION_NONCE_BYTES] = nonce.try_into().map_err(|_| denied())?;
        if revision == 0 {
            return Err(denied());
        }
        let (egress, model_hosts) = match &self.profile_store {
            Some(store) => {
                let network =
                    workspace_runtime::operational_settings::app_settings(store.as_ref())?
                        .sandboxing
                        .network_policy;
                let profiles = store::list_provider_profiles(store)?;
                if !profiles.unavailable.is_empty() {
                    return Err(denied());
                }
                let registry = store.load_configured_account_registry()?;
                let (policy, credentials) = ProfileCredentials::from_configuration(
                    &profiles.profiles,
                    &registry,
                    account_id,
                )?;
                let policy = match network {
                    AgentNetworkPolicy::Off => EgressPolicy::new(Vec::new()),
                    AgentNetworkPolicy::Allowlist => policy,
                };
                let model_hosts = if network == AgentNetworkPolicy::Allowlist {
                    credentials.model_hosts()
                } else {
                    Vec::new()
                };
                (
                    Arc::new(SessionEgress {
                        service: EgressService::new(policy),
                        credentials: Arc::new(credentials),
                        unapproved_hosts: Vec::new(),
                    }),
                    model_hosts,
                )
            }
            None => (Arc::clone(&self.default_egress), Vec::new()),
        };
        let mut sessions = self.sessions.lock().map_err(|_| denied())?;
        if sessions.contains_key(session) {
            return Err(denied());
        }
        let (mut gateway, capability) = Gateway::new(session.clone())?;
        let _channel = gateway.open(session, &capability)?;
        let bytes = capability.as_bytes().to_vec();
        let credentials = Arc::clone(&egress.credentials);
        sessions.insert(
            session.clone(),
            SessionCapability {
                gateway,
                nonce,
                revision,
                revoked: false,
                egress,
                credentials,
                model_hosts,
            },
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

    fn switch_policy(
        &self,
        session: &MicroVmSessionId,
        repository_id: &str,
        setup_hosts: &[String],
        agent_hosts: &[String],
        credentials_enabled: bool,
    ) -> Result<()> {
        let unavailable =
            || Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable };
        let hosts = if credentials_enabled { agent_hosts } else { setup_hosts };
        let network_off = match self.profile_store.as_ref() {
            Some(store) => {
                workspace_runtime::operational_settings::app_settings(store.as_ref())?
                    .sandboxing
                    .network_policy
                    == AgentNetworkPolicy::Off
            }
            None => false,
        };
        if network_off && !hosts.is_empty() {
            return Err(unavailable());
        }
        let allowed = hosts
            .iter()
            .map(|host| {
                AllowedHost::new(host, vec![EgressMethod::Get, EgressMethod::Post])
                    .map_err(|_| unavailable())
            })
            .collect::<Result<Vec<_>>>()?;
        let approved = if !hosts.is_empty() {
            match self.profile_store.as_ref() {
                Some(store) => {
                    let digest = workspace_runtime::agent_environment::agent_host_set_digest(
                        setup_hosts,
                        agent_hosts,
                    )?;
                    store::agent_egress_hosts_approved(store, repository_id, &digest)?
                }
                None => false,
            }
        } else {
            true
        };
        let mut sessions = self.sessions.lock().map_err(|_| unavailable())?;
        let record = sessions.get_mut(session).ok_or_else(unavailable)?;
        if record.revoked {
            return Err(unavailable());
        }
        let model_hosts = if credentials_enabled && !network_off {
            record.model_hosts.clone()
        } else {
            Vec::new()
        };
        let mut policy_hosts = if approved { allowed } else { Vec::new() };
        for host in model_hosts.iter().copied() {
            policy_hosts.push(
                AllowedHost::new(host, vec![EgressMethod::Get, EgressMethod::Post])
                    .map_err(|_| unavailable())?,
            );
        }
        record.egress = Arc::new(SessionEgress {
            service: EgressService::new(EgressPolicy::new(policy_hosts)),
            credentials: if credentials_enabled {
                Arc::clone(&record.credentials)
            } else {
                Arc::new(NoCredentials)
            },
            unapproved_hosts: if approved {
                Vec::new()
            } else {
                hosts
                    .iter()
                    .filter(|host| {
                        !model_hosts.iter().any(|model| host_pattern_matches(host, model))
                    })
                    .cloned()
                    .collect()
            },
        });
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
            if let Some(store) = self.profile_store.as_ref()
                && workspace_runtime::operational_settings::app_settings(store.as_ref())?
                    .sandboxing
                    .network_policy
                    == AgentNetworkPolicy::Off
            {
                return Ok(GatewayEgressOutcome {
                    decisions: vec![GatewayEgressDecision {
                        host: event_host(&request.url)?,
                        verdict: GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed),
                    }],
                    response: Err(denied()),
                });
            }
            let method = match request.method {
                GatewayEgressMethod::Get => EgressMethod::Get,
                GatewayEgressMethod::Post => EgressMethod::Post,
            };
            let egress = {
                let sessions = self.sessions.lock().map_err(|_| denied())?;
                Arc::clone(&sessions.get(&session).ok_or_else(denied)?.egress)
            };
            let host = event_host(&request.url)?;
            if egress
                .unapproved_hosts
                .iter()
                .any(|allowed| host_pattern_matches(allowed, host.as_str()))
            {
                return Ok(GatewayEgressOutcome {
                    decisions: vec![GatewayEgressDecision {
                        host,
                        verdict: GatewayEgressVerdict::Denied(
                            EgressDenyReason::HostApprovalRequired,
                        ),
                    }],
                    response: Err(denied()),
                });
            }
            let exchange = egress
                .service
                .execute(
                    session,
                    EgressRequest {
                        url: request.url,
                        method,
                        account_id: request.account_id,
                        headers: request.headers,
                    },
                    &request.body,
                    self.resolver.as_ref(),
                    self.transport.as_ref(),
                    egress.credentials.as_ref(),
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
                    body: match response.body {
                        EgressBody::Complete(bytes) => GatewayEgressBody::Complete(bytes),
                        EgressBody::Streaming(receiver) => GatewayEgressBody::Streaming(receiver),
                    },
                }),
            })
        })
    }
}

fn host_pattern_matches(pattern: &str, host: &str) -> bool {
    if let Some(suffix) = pattern.strip_prefix("*.") {
        host.split_once('.')
            .is_some_and(|(label, remainder)| !label.is_empty() && remainder == suffix)
    } else {
        pattern == host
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
        EgressRefusal::ResolutionTimedOut => EgressDenyReason::ResolutionTimedOut,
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
