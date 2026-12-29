use agents::microvm::session::{
    GatewayEgressBody, GatewayEgressDecision, GatewayEgressMethod, GatewayEgressOutcome,
    GatewayEgressRequest, GatewayEgressResponse, GatewayEgressVerdict, GatewayFuture,
    InstallGatewayFactory, SessionGateway,
};
use providers::egress::{
    AllowedHost, CredentialAttachment, EGRESS_FIRST_REPLY_TIMEOUT, EgressBody, EgressDecision,
    EgressExchange, EgressExchangeContext, EgressMethod, EgressPolicy, EgressRefusal,
    EgressRequest, EgressResponse, EgressService, Gateway, GatewayCapability, GoogleAccountSlot,
    HostScopedCredentials, HttpTransport, NoCredentials, PinnedHttpsTransport, ProfileCredentials,
    Resolver, SystemResolver,
};
use providers::model_keys::{OsModelKeychain, model_price};
use providers::model_spend::RunSpendMeter;
use providers::subscription_auth::{
    GuestCodexRefresh, SubscriptionSource, begin_guest_codex_refresh, settle_guest_codex_refresh,
    settle_guest_codex_refresh_stream,
};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::AgentNetworkPolicy;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, RunSpendingLimit,
};
use shared_types::agent_runtime::{AgentRunId, AgentRunInput};
use shared_types::microvm::{EgressDenyReason, EgressHost};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::antigravity::antigravity_sign_in_subject;
use tokio::sync::OnceCell;
use workspace_runtime::agent_run_credential::InjectedCredentials;
use workspace_runtime::flow_spending::flow_limit_for_run;

const SESSION_NONCE_BYTES: usize = 32;
const CLAUDE_HELPER_MODELS: [&str; 2] = ["claude-haiku-4-5", "claude-haiku-4-5-20251001"];
const MODEL_VARIANT_START: char = '[';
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
    model_hosts: Vec<String>,
    refresh_profile: Option<(AccountId, PathBuf)>,
    run_id: Option<AgentRunId>,
    key_run: Option<Arc<KeyRun>>,
}

struct KeyRun {
    account: AccountProfile,
    meter: OnceCell<Arc<RunSpendMeter>>,
}

struct ConfiguredEgress {
    egress: Arc<SessionEgress>,
    model_hosts: Vec<String>,
    refresh_profile: Option<(AccountId, PathBuf)>,
    key_run: Option<Arc<KeyRun>>,
}

enum EgressAccount<'a> {
    Registered(Option<&'a AccountId>),
    Injected(AccountToolKind, &'a AccountId, Vec<u8>),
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
    antigravity_sign_in: Option<GoogleAccountSlot>,
    direct_account: Option<AccountId>,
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
            antigravity_sign_in: None,
            direct_account: None,
            resolver,
            transport,
        }
    }

    pub(crate) fn for_host_key(mut self, account: AccountId) -> Result<Self> {
        self.direct_account = Some(account);
        self.host_key_configuration()?;
        Ok(self)
    }

    pub(crate) fn host_key_configuration(
        &self,
    ) -> Result<(AccountProfile, EgressPolicy, ProfileCredentials)> {
        let store = self.profile_store.as_ref().ok_or_else(denied)?;
        let registry = store.load_configured_account_registry()?;
        let account = registry
            .accounts()
            .iter()
            .find(|account| Some(&account.id) == self.direct_account.as_ref())
            .ok_or_else(denied)?
            .clone();
        if !workspace_runtime::agent_run_accounts::account_usable(&account) {
            return Err(Error::OpenAiKeysDisabled);
        }
        let (policy, credentials) = ProfileCredentials::for_key_account(&account)?;
        Ok((account, policy, credentials))
    }

    pub fn for_antigravity_sign_in(mut self, subject: GoogleAccountSlot) -> Self {
        self.antigravity_sign_in = Some(subject);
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
        let ConfiguredEgress { egress, model_hosts, refresh_profile, key_run } = match &self
            .profile_store
        {
            Some(store) => self.configured_egress(store, EgressAccount::Registered(account_id))?,
            None => ConfiguredEgress {
                egress: Arc::clone(&self.default_egress),
                model_hosts: Vec::new(),
                refresh_profile: None,
                key_run: None,
            },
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
                key_run,
            },
        );
        Ok(bytes)
    }

    fn bind_run(&self, session: &MicroVmSessionId, run_id: AgentRunId) -> Result<()> {
        let injected = match (&self.profile_store, self.injected_credentials.egress(run_id)?) {
            (Some(store), Some((tool, account))) => {
                let profile = self.injected_credentials.get(run_id)?.ok_or_else(denied)?;
                let payload = profile.subscription_payload().to_vec();
                let injected = EgressAccount::Injected(tool, &account, payload);
                Some(self.configured_egress(store, injected)?)
            }
            (None, Some(_)) => return Err(denied()),
            (_, None) => None,
        };
        let mut sessions = self.sessions.lock().map_err(|_| denied())?;
        let record = sessions.get_mut(session).ok_or_else(denied)?;
        if let Some(injected) = injected {
            record.credentials = Arc::clone(&injected.egress.credentials);
            record.egress = injected.egress;
            record.model_hosts = injected.model_hosts;
            record.refresh_profile = injected.refresh_profile;
            record.key_run = injected.key_run;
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
        for host in &model_hosts {
            policy_hosts.push(
                AllowedHost::new(host, vec![EgressMethod::Get, EgressMethod::Post])
                    .map_err(|_| unavailable())?,
            );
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
            let refresh = is_codex_refresh(&request.url);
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

    async fn spend_meter(
        &self,
        account: &AccountProfile,
        run_id: AgentRunId,
        session: &MicroVmSessionId,
    ) -> Result<Arc<RunSpendMeter>> {
        let store = self.profile_store.as_ref().ok_or_else(denied)?;
        let limit = account.run_spending_limit().map_err(|_| denied())?.ok_or_else(denied)?;
        let record = store.get_agent_run(run_id).await?;
        let model = account
            .credential
            .endpoint_model()
            .or_else(|| {
                let model = record.input.as_ref().and_then(AgentRunInput::provider_model)?;
                model.as_str().split(MODEL_VARIANT_START).next()
            })
            .ok_or(Error::AgentRun { reason: AgentRunError::ModelRequired })?;
        let price = match limit {
            RunSpendingLimit::UsdCents(_) => Some(
                model_price(
                    &account.credential,
                    account.tool,
                    model,
                    &OsModelKeychain,
                    self.resolver.as_ref(),
                    self.transport.as_ref(),
                )
                .await?,
            ),
            RunSpendingLimit::Tokens(_) => None,
        };
        let mut models = vec![model.to_owned()];
        if account.tool == AccountToolKind::ClaudeCode {
            models.extend(CLAUDE_HELPER_MODELS.map(str::to_owned));
        }
        let spending = store::RunSpending {
            run_id,
            session: session.as_str().to_owned(),
            limit,
            flow_limit: flow_limit_for_run(store.as_ref(), run_id, limit).await?,
        };
        RunSpendMeter::new(Arc::clone(store), spending, models, price).map(Arc::new)
    }

    fn configured_egress(
        &self,
        store: &store::SqlStore,
        account: EgressAccount<'_>,
    ) -> Result<ConfiguredEgress> {
        let network =
            workspace_runtime::operational_settings::app_settings(store)?.sandboxing.network_policy;
        if self.direct_account.is_some() {
            if network == AgentNetworkPolicy::Off {
                return Err(Error::AgentRun {
                    reason: AgentRunError::EnvironmentNetworkUnavailable,
                });
            }
            let (account, policy, credentials) = self.host_key_configuration()?;
            return Ok(ConfiguredEgress {
                model_hosts: credentials.model_hosts(),
                egress: Arc::new(SessionEgress {
                    service: EgressService::new(policy),
                    credentials: Arc::new(credentials),
                    unapproved_hosts: Vec::new(),
                    refresh_enabled: false,
                }),
                refresh_profile: None,
                key_run: Some(Arc::new(KeyRun { account, meter: OnceCell::new() })),
            });
        }
        let profiles = store::list_provider_profiles(store)?;
        if !profiles.unavailable.is_empty() {
            return Err(denied());
        }
        let (refresh_profile, key_run, (policy, credentials)) = match account {
            EgressAccount::Registered(account_id) => {
                let registry = store.load_configured_account_registry()?;
                let selected = account_id
                    .and_then(|id| registry.accounts().iter().find(|account| &account.id == id));
                let key_run = selected.filter(|account| account.paid_by_key()).map(|account| {
                    Arc::new(KeyRun { account: account.clone(), meter: OnceCell::new() })
                });
                let refresh_profile = selected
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
                if let Some(account) = selected
                    && let AccountCredentialReference::SubscriptionProfile = &account.credential
                    && let Some(root) = &self.profile_root
                {
                    let directory = root.join(account.directory_name());
                    if account.tool == AccountToolKind::Antigravity {
                        credentials.hold_google_account(antigravity_sign_in_subject(&directory)?);
                    } else {
                        credentials.hold_subscription(
                            &account.id,
                            SubscriptionSource::Profile {
                                tool: account.tool,
                                profile_root: root.clone(),
                                directory,
                            },
                        );
                    }
                }
                if let Some((account, slot)) = account_id.zip(self.antigravity_sign_in.as_ref()) {
                    credentials.allow_antigravity_sign_in(&mut policy, account)?;
                    credentials.learn_google_account(Arc::clone(slot));
                }
                (refresh_profile, key_run, (policy, credentials))
            }
            EgressAccount::Injected(tool, account_id, bytes) => {
                let (policy, mut credentials) = ProfileCredentials::from_injected_subscription(
                    &profiles.profiles,
                    tool,
                    account_id,
                )?;
                credentials
                    .hold_subscription(account_id, SubscriptionSource::Payload { tool, bytes });
                (None, None, (policy, credentials))
            }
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
        Ok(ConfiguredEgress {
            egress: Arc::new(SessionEgress {
                service: EgressService::new(policy),
                credentials: Arc::new(credentials),
                unapproved_hosts: Vec::new(),
                refresh_enabled: refresh_profile.is_some()
                    && network == AgentNetworkPolicy::Allowlist,
            }),
            model_hosts,
            refresh_profile,
            key_run,
        })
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
        };
        let (mut egress, refresh_profile, run_id, key_run) = {
            let sessions = self.sessions.lock().map_err(|_| denied())?;
            let record = sessions.get(&session).ok_or_else(denied)?;
            (
                Arc::clone(&record.egress),
                record.refresh_profile.clone(),
                record.run_id,
                record.key_run.clone(),
            )
        };
        if self.direct_account.is_some() {
            let (account, policy, credentials) = self.host_key_configuration()?;
            let original = &key_run.as_ref().ok_or_else(denied)?.account;
            if account.tool != original.tool
                || account.credential.service_url(account.tool)
                    != original.credential.service_url(original.tool)
                || request.account_id != account.id.as_str()
                || run_id.is_none()
            {
                return Err(denied());
            }
            egress = Arc::new(SessionEgress {
                service: EgressService::new(policy),
                credentials: Arc::new(credentials),
                unapproved_hosts: Vec::new(),
                refresh_enabled: false,
            });
        }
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
        let pending_refresh = if is_codex_refresh(&request.url) {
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
        let spend = match key_run.zip(run_id) {
            Some((key_run, run_id)) if method == EgressMethod::Post => {
                let open = || self.spend_meter(&key_run.account, run_id, &session);
                Some(Arc::clone(key_run.meter.get_or_try_init(open).await?))
            }
            Some(_) | None => None,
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
                            spend,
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
            EgressExchangeContext { session, first_reply_deadline: deadline, spend: None },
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

fn is_codex_refresh(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| url.as_str() == CODEX_REFRESH_URL)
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
        EgressRefusal::PathNotAllowed => EgressDenyReason::PathNotAllowed,
        EgressRefusal::ForeignCredential => EgressDenyReason::ForeignCredential,
        EgressRefusal::WrongSession
        | EgressRefusal::WrongNonce
        | EgressRefusal::InvalidRequest
        | EgressRefusal::Revoked
        | EgressRefusal::WrongCapability => EgressDenyReason::InvalidRequest,
        EgressRefusal::RequestTooLarge => EgressDenyReason::RequestTooLarge,
        EgressRefusal::IdentityUnverified => EgressDenyReason::IdentityUnverified,
        EgressRefusal::KnownHostBlocked => EgressDenyReason::KnownHostBlocked,
    }
}

fn denied() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Egress, reason: MicroVmRefusal::EgressDenied }
}
