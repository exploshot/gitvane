use agents::microvm::session::{
    GatewayEgressBody, GatewayEgressDecision, GatewayEgressMethod, GatewayEgressOutcome,
    GatewayEgressRequest, GatewayEgressResponse, GatewayEgressVerdict, GatewayFuture,
    InstallGatewayFactory, SessionGateway,
};
use providers::egress::{
    AllowedHost, CredentialAttachment, EGRESS_FIRST_REPLY_TIMEOUT, EgressBody, EgressDecision,
    EgressExchange, EgressExchangeContext, EgressMethod, EgressPolicy, EgressRefusal,
    EgressRequest, EgressResponse, EgressService, Gateway, GatewayCapability,
    HostScopedCredentials, HttpTransport, NoCredentials, PinnedHttpsTransport, ProfileCredentials,
    Resolver, SystemResolver, model_host_methods,
};
use providers::subscription_auth::{
    GuestCodexRefresh, begin_guest_codex_refresh, settle_guest_codex_refresh,
    settle_guest_codex_refresh_stream,
};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::AgentNetworkPolicy;
use shared_types::account_registry::{AccountCredentialReference, AccountId, AccountToolKind};
use shared_types::agent_runtime::AgentRunId;
use shared_types::microvm::{EgressDenyReason, EgressHost};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use workspace_runtime::agent_run_credential::InjectedCredentials;

const SESSION_NONCE_BYTES: usize = 32;
const INVALID_EVENT_HOST: &str = "<invalid>";
const CODEX_REFRESH_URL: &str = "https://auth.openai.com/oauth/token";
const REFRESH_REPLY_STATUS: u16 = 200;
const REFRESH_SETTLE_TIMEOUT: Duration = Duration::from_secs(30);
const EGRESS_GATEWAY_REPLY_GRACE: Duration = Duration::from_secs(1);

struct SessionCapability {
    gateway: Gateway,
    nonce: [u8; SESSION_NONCE_BYTES],
    revision: u64,
    revoked: bool,
    egress: Arc<SessionEgress>,
    credentials: Arc<dyn CredentialAttachment>,
    model_hosts: Vec<&'static str>,
    refresh_profile: Option<(AccountId, PathBuf)>,
    run_id: Option<AgentRunId>,
}

type ConfiguredEgress = (Arc<SessionEgress>, Vec<&'static str>, Option<(AccountId, PathBuf)>);

enum EgressAccount<'a> {
    Registered(Option<&'a AccountId>),
    Injected(AccountToolKind, &'a AccountId),
}

struct SessionEgress {
    service: EgressService,
    credentials: Arc<dyn CredentialAttachment>,
    unapproved_hosts: Vec<String>,
    refresh_enabled: bool,
}

pub struct ProviderSessionGateway {
    sessions: Mutex<HashMap<MicroVmSessionId, SessionCapability>>,
    default_egress: Arc<SessionEgress>,
    profile_store: Option<Arc<store::SqlStore>>,
    profile_root: Option<PathBuf>,
    injected_credentials: InjectedCredentials,
    antigravity_sign_in: bool,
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
                refresh_enabled: false,
            }),
            profile_store: None,
            profile_root: None,
            injected_credentials: InjectedCredentials::default(),
            antigravity_sign_in: false,
            resolver,
            transport,
        }
    }

    pub fn for_antigravity_sign_in(mut self) -> Self {
        self.antigravity_sign_in = true;
        self
    }

    pub fn with_profile_root(mut self, profile_root: PathBuf) -> Self {
        self.profile_root = Some(profile_root);
        self
    }

    pub fn with_injected_credentials(mut self, credentials: InjectedCredentials) -> Self {
        self.injected_credentials = credentials;
        self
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

pub fn install_gateways(store: Arc<store::SqlStore>) -> Arc<InstallGatewayFactory> {
    install_gateways_with_components(
        store,
        Arc::new(SystemResolver),
        Arc::new(PinnedHttpsTransport),
    )
}

pub fn install_gateways_with_components(
    store: Arc<store::SqlStore>,
    resolver: Arc<dyn Resolver + Send + Sync>,
    transport: Arc<dyn HttpTransport>,
) -> Arc<InstallGatewayFactory> {
    Arc::new(move |hosts: &[String]| -> Result<Arc<dyn SessionGateway>> {
        let network = workspace_runtime::operational_settings::app_settings(store.as_ref())?
            .sandboxing
            .network_policy;
        let allowed = match network {
            AgentNetworkPolicy::Off => Vec::new(),
            AgentNetworkPolicy::Allowlist => hosts
                .iter()
                .map(|host| AllowedHost::new(host, vec![EgressMethod::Get]))
                .collect::<Result<Vec<_>>>()?,
        };
        Ok(Arc::new(ProviderSessionGateway::with_components(
            EgressPolicy::new(allowed),
            Arc::new(NoCredentials),
            Arc::clone(&resolver),
            Arc::clone(&transport),
        )))
    })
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
        let (egress, model_hosts, refresh_profile) = match &self.profile_store {
            Some(store) => self.configured_egress(store, EgressAccount::Registered(account_id))?,
            None => (Arc::clone(&self.default_egress), Vec::new(), None),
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
                refresh_profile,
                run_id: None,
            },
        );
        Ok(bytes)
    }

    fn bind_run(&self, session: &MicroVmSessionId, run_id: AgentRunId) -> Result<()> {
        let injected = match (&self.profile_store, self.injected_credentials.egress(run_id)?) {
            (Some(store), Some((tool, account))) => {
                Some(self.configured_egress(store, EgressAccount::Injected(tool, &account))?)
            }
            (None, Some(_)) => return Err(denied()),
            (_, None) => None,
        };
        let mut sessions = self.sessions.lock().map_err(|_| denied())?;
        let record = sessions.get_mut(session).ok_or_else(denied)?;
        if let Some((egress, model_hosts, refresh_profile)) = injected {
            record.credentials = Arc::clone(&egress.credentials);
            record.egress = egress;
            record.model_hosts = model_hosts;
            record.refresh_profile = refresh_profile;
        }
        record.run_id = Some(run_id);
        Ok(())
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
            policy_hosts
                .push(AllowedHost::new(host, model_host_methods(host)).map_err(|_| unavailable())?);
        }
        record.egress = Arc::new(SessionEgress {
            service: EgressService::new(EgressPolicy::new(policy_hosts)),
            credentials: if credentials_enabled {
                Arc::new(HostScopedCredentials::new(
                    Arc::clone(&record.credentials),
                    model_hosts.clone(),
                ))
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
            refresh_enabled: credentials_enabled
                && !network_off
                && record.refresh_profile.is_some(),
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
            let host = event_host(&request.url)?;
            let refresh = request.url == CODEX_REFRESH_URL;
            let deadline = tokio::time::Instant::now() + EGRESS_FIRST_REPLY_TIMEOUT;
            let result = tokio::time::timeout(
                EGRESS_FIRST_REPLY_TIMEOUT + EGRESS_GATEWAY_REPLY_GRACE,
                self.request_checked(session.clone(), nonce, revision, request, deadline),
            )
            .await;
            match result {
                Ok(Ok(outcome)) => Ok(outcome),
                Ok(Err(error)) => Ok(gateway_error_outcome(host, error)),
                Err(_) => {
                    let error = if refresh {
                        Error::SubscriptionRefreshInterrupted
                    } else {
                        Error::MicroVmFailed {
                            stage: MicroVmStage::Egress,
                            session_id: session,
                            cause: None,
                        }
                    };
                    Ok(gateway_error_outcome(host, error))
                }
            }
        })
    }
}

impl ProviderSessionGateway {
    async fn run_injected(&self, run_id: AgentRunId) -> Result<bool> {
        match &self.profile_store {
            Some(store) => store.agent_run_injected(run_id).await,
            None => self.injected_credentials.holds(run_id),
        }
    }

    fn configured_egress(
        &self,
        store: &store::SqlStore,
        account: EgressAccount<'_>,
    ) -> Result<ConfiguredEgress> {
        let network =
            workspace_runtime::operational_settings::app_settings(store)?.sandboxing.network_policy;
        let profiles = store::list_provider_profiles(store)?;
        if !profiles.unavailable.is_empty() {
            return Err(denied());
        }
        let (refresh_profile, (policy, credentials)) = match account {
            EgressAccount::Registered(account_id) => {
                let registry = store.load_configured_account_registry()?;
                let refresh_profile = account_id
                    .and_then(|id| registry.accounts().iter().find(|account| &account.id == id))
                    .filter(|account| {
                        account.enabled
                            && account.tool == AccountToolKind::Codex
                            && matches!(
                                &account.credential,
                                AccountCredentialReference::SubscriptionProfile
                            )
                    })
                    .and_then(|account| {
                        self.profile_root
                            .as_ref()
                            .map(|root| (account.id.clone(), root.join(account.directory_name())))
                    });
                let (mut policy, mut credentials) = ProfileCredentials::from_configuration(
                    &profiles.profiles,
                    &registry,
                    account_id,
                )?;
                if let Some(account) = account_id.filter(|_| self.antigravity_sign_in) {
                    credentials.allow_antigravity_sign_in(&mut policy, account)?;
                }
                (refresh_profile, (policy, credentials))
            }
            EgressAccount::Injected(tool, account_id) => (
                None,
                ProfileCredentials::from_injected_subscription(
                    &profiles.profiles,
                    tool,
                    account_id,
                )?,
            ),
        };
        let policy = match network {
            AgentNetworkPolicy::Off => EgressPolicy::new(Vec::new()),
            AgentNetworkPolicy::Allowlist => policy,
        };
        let model_hosts = if network == AgentNetworkPolicy::Allowlist {
            credentials.model_hosts()
        } else {
            Vec::new()
        };
        Ok((
            Arc::new(SessionEgress {
                service: EgressService::new(policy),
                credentials: Arc::new(credentials),
                unapproved_hosts: Vec::new(),
                refresh_enabled: refresh_profile.is_some()
                    && network == AgentNetworkPolicy::Allowlist,
            }),
            model_hosts,
            refresh_profile,
        ))
    }

    async fn request_checked(
        &self,
        session: MicroVmSessionId,
        nonce: [u8; SESSION_NONCE_BYTES],
        revision: u64,
        request: GatewayEgressRequest,
        deadline: tokio::time::Instant,
    ) -> Result<GatewayEgressOutcome> {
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
            GatewayEgressMethod::Connect => EgressMethod::Connect,
        };
        let (egress, refresh_profile, run_id) = {
            let sessions = self.sessions.lock().map_err(|_| denied())?;
            let record = sessions.get(&session).ok_or_else(denied)?;
            (Arc::clone(&record.egress), record.refresh_profile.clone(), record.run_id)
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
                    verdict: GatewayEgressVerdict::Denied(EgressDenyReason::HostApprovalRequired),
                }],
                response: Err(denied()),
            });
        }
        let pending_refresh = if request.url == CODEX_REFRESH_URL {
            if let Some(run_id) = run_id
                && self.run_injected(run_id).await?
            {
                return Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed });
            }
            if !egress.refresh_enabled {
                return Err(denied());
            }
            let (account_id, directory) = refresh_profile.ok_or_else(denied)?;
            if method != EgressMethod::Post || request.account_id != account_id.as_str() {
                return Err(denied());
            }
            let root = self.profile_root.as_ref().ok_or_else(denied)?;
            let pending = begin_guest_codex_refresh(root, &directory, &request.body).await?;
            if let Some(body) = pending.refreshed_elsewhere() {
                return Ok(GatewayEgressOutcome {
                    decisions: Vec::new(),
                    response: Ok(GatewayEgressResponse {
                        status: REFRESH_REPLY_STATUS,
                        body: GatewayEgressBody::Complete(body.to_vec()),
                    }),
                });
            }
            Some(pending)
        } else {
            None
        };
        let guest_request = EgressRequest {
            url: request.url,
            method,
            account_id: request.account_id,
            headers: request.headers,
        };
        let EgressExchange { decisions, response } = match pending_refresh {
            Some(pending) => tokio::spawn(exchange_codex_refresh(
                egress,
                Arc::clone(&self.resolver),
                Arc::clone(&self.transport),
                session,
                guest_request,
                pending,
            ))
            .await
            .map_err(|_| Error::SubscriptionRefreshInterrupted)??,
            None => {
                let EgressExchange { decisions, response } = egress
                    .service
                    .execute_until(
                        EgressExchangeContext {
                            session: session.clone(),
                            first_reply_deadline: deadline,
                        },
                        guest_request,
                        &request.body,
                        self.resolver.as_ref(),
                        self.transport.as_ref(),
                        egress.credentials.as_ref(),
                    )
                    .await?;
                let connect_failed = response.is_err()
                    && decisions
                        .iter()
                        .any(|event| event.decision == EgressDecision::ConnectFailed);
                let response = if connect_failed {
                    Err(Error::MicroVmFailed {
                        stage: MicroVmStage::Egress,
                        session_id: session,
                        cause: None,
                    })
                } else {
                    response
                };
                EgressExchange { decisions, response }
            }
        };
        let mut decisions =
            decisions.into_iter().map(gateway_decision).collect::<Result<Vec<_>>>()?;
        if response.is_err() && decisions.is_empty() {
            decisions.push(GatewayEgressDecision {
                host,
                verdict: GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed),
            });
        }
        Ok(GatewayEgressOutcome {
            decisions,
            response: response.map(|response| GatewayEgressResponse {
                status: response.status,
                body: match response.body {
                    EgressBody::Complete(bytes) => GatewayEgressBody::Complete(bytes),
                    EgressBody::Streaming(receiver) => GatewayEgressBody::Streaming(receiver),
                    EgressBody::Chunked(receiver) => GatewayEgressBody::Chunked(receiver),
                    EgressBody::WebSocket { accept, sender, receiver } => {
                        GatewayEgressBody::WebSocket { accept, sender, receiver }
                    }
                },
            }),
        })
    }
}

async fn exchange_codex_refresh(
    egress: Arc<SessionEgress>,
    resolver: Arc<dyn Resolver + Send + Sync>,
    transport: Arc<dyn HttpTransport>,
    session: MicroVmSessionId,
    request: EgressRequest,
    pending: GuestCodexRefresh,
) -> Result<EgressExchange> {
    let deadline = tokio::time::Instant::now() + REFRESH_SETTLE_TIMEOUT;
    let outbound_body = pending.outbound_body().to_vec();
    let EgressExchange { decisions, response } = egress
        .service
        .execute_until(
            EgressExchangeContext { session, first_reply_deadline: deadline },
            request,
            &outbound_body,
            resolver.as_ref(),
            transport.as_ref(),
            egress.credentials.as_ref(),
        )
        .await
        .map_err(|_| Error::SubscriptionRefreshInterrupted)?;
    let response = match response {
        Ok(EgressResponse { status, body }) => {
            let settled = match body {
                EgressBody::Complete(body) => settle_guest_codex_refresh(pending, status, &body),
                EgressBody::Streaming(receiver) | EgressBody::Chunked(receiver) => {
                    tokio::time::timeout_at(
                        deadline,
                        settle_guest_codex_refresh_stream(pending, status, receiver),
                    )
                    .await
                    .map_err(|_| Error::SubscriptionRefreshInterrupted)
                    .and_then(|settled| settled)
                }
                EgressBody::WebSocket { .. } => Err(Error::SubscriptionRefreshInterrupted),
            };
            settled.map(|body| EgressResponse { status, body: EgressBody::Complete(body) })
        }
        Err(_) => Err(Error::SubscriptionRefreshInterrupted),
    };
    Ok(EgressExchange { decisions, response })
}

fn gateway_error_outcome(host: EgressHost, error: Error) -> GatewayEgressOutcome {
    let reason = match &error {
        Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDenied,
        } => EgressDenyReason::InvalidRequest,
        _ => EgressDenyReason::TransportFailed,
    };
    GatewayEgressOutcome {
        decisions: vec![GatewayEgressDecision {
            host,
            verdict: GatewayEgressVerdict::Denied(reason),
        }],
        response: Err(error),
    }
}

fn gateway_decision(event: providers::egress::EgressEvent) -> Result<GatewayEgressDecision> {
    let verdict = match event.decision {
        EgressDecision::Allowed => GatewayEgressVerdict::Allowed {
            status: event.status.ok_or_else(denied)?,
            elapsed_ms: event.elapsed_ms.ok_or_else(denied)?,
        },
        EgressDecision::ConnectFailed => {
            GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed)
        }
        EgressDecision::Refused(reason) => GatewayEgressVerdict::Denied(deny_reason(reason)),
    };
    Ok(GatewayEgressDecision { host: EgressHost::try_from(event.host)?, verdict })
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
