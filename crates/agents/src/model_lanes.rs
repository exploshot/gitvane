use std::future::Future;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use shared_errors::{AgentToolingRejection, Error, InvalidRequestSite, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::agent_tooling::{AgentStreamEvent, LimitSignal, ModelField, ModelLane};
use url::Url;

use crate::cli_driver::{CLAUDE_CONFIG_DIR_KEY, CODEX_HOME_KEY, GUEST_EGRESS_ACCOUNT_KEY};
use crate::microvm::session::{CLAUDE_GUEST_PROFILE, CODEX_GUEST_PROFILE};
use crate::{
    AccountLeaseGuard, AccountPool, AgentCliDriver, AgentLaunchRequest, AntigravityDriver,
    ClaudeCodeDriver, CodexDriver, CodexLocalProvider, GuestCommandSpec, PoolAdmission,
    PoolPackage,
};

const API_VERSION: &str = "v1";
const LOCAL_VERSION: &str = "v1";
const OPENAI_API_ENDPOINT: &str = "https://api.openai.com/";
const ANTHROPIC_API_ENDPOINT: &str = "https://api.anthropic.com/";

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelVendor {
    OpenAi,
    Anthropic,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalModelEndpoint {
    origin: Url,
}

impl LocalModelEndpoint {
    pub fn parse(raw: &str) -> Result<Self> {
        let rest = raw
            .strip_prefix("http://")
            .ok_or_else(|| rejected(AgentToolingRejection::ModelRejected))?;
        let authority = match rest.strip_suffix('/') {
            Some(authority) => authority,
            None => rest,
        };
        let socket = authority
            .parse::<SocketAddr>()
            .map_err(|_| rejected(AgentToolingRejection::ModelRejected))?;
        if !socket.ip().is_loopback() || socket.port() == 0 || authority != socket.to_string() {
            return Err(rejected(AgentToolingRejection::ModelRejected));
        }
        let origin = Url::parse(raw).map_err(|_| rejected(AgentToolingRejection::ModelRejected))?;
        Ok(Self { origin })
    }

    pub fn as_str(&self) -> &str {
        self.origin.as_str()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelRunOutcome {
    Completed { model: String, text: String, latency_ms: u64 },
    Limited(LimitSignal),
}

pub type ModelRunFuture<'a> = Pin<Box<dyn Future<Output = Result<ModelRunOutcome>> + Send + 'a>>;

pub trait ModelLaneRunner: Send + Sync {
    fn run<'a>(&'a self, launch: &'a LaneLaunch, observed_at_ms: i64) -> ModelRunFuture<'a>;
}

pub fn validate_api_model_endpoint(raw: &str) -> Result<()> {
    let url = Url::parse(raw).map_err(|_| rejected(AgentToolingRejection::ModelRejected))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(rejected(AgentToolingRejection::ModelRejected));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneHealth {
    Ready,
    Unavailable,
}

pub enum LaneLaunch {
    Subscription(GuestCommandSpec),
    ApiKey {
        endpoint: String,
        handle: String,
        model: ModelField,
        input: String,
        vendor: ModelVendor,
    },
    Local {
        endpoint: LocalModelEndpoint,
        model: ModelField,
        input: String,
    },
}

impl LaneLaunch {
    pub async fn run_provider(
        &self,
        observed_at_ms: i64,
        runner: Option<&dyn ModelLaneRunner>,
    ) -> Result<ModelRunOutcome> {
        match self {
            Self::Subscription(_) => Err(rejected(AgentToolingRejection::ProtocolRejected)),
            Self::ApiKey { .. } | Self::Local { .. } => {
                runner
                    .ok_or_else(|| rejected(AgentToolingRejection::ModelUnavailable))?
                    .run(self, observed_at_ms)
                    .await
            }
        }
    }
}

pub enum LaneObservation<'a> {
    Cli(&'a AgentStreamEvent),
    Provider(&'a ModelRunOutcome),
}

pub trait ModelLaneAdapter: Send + Sync {
    fn lane(&self) -> ModelLane;
    fn vendor(&self, profile: &AccountProfile) -> &'static str;
    fn version(&self, profile: &AccountProfile) -> &'static str;
    fn supports(&self, credential: &AccountCredentialReference) -> bool;
    fn health(&self, profile: &AccountProfile) -> Result<LaneHealth> {
        Ok(if profile.enabled && self.supports(&profile.credential) {
            LaneHealth::Ready
        } else {
            LaneHealth::Unavailable
        })
    }
    fn prepare(
        &self,
        profile: &AccountProfile,
        model: &ModelField,
        request: &AgentLaunchRequest,
        profile_root: &Path,
    ) -> Result<LaneLaunch>;
    fn limit(&self, observation: LaneObservation<'_>) -> Option<LimitSignal> {
        match observation {
            LaneObservation::Cli(AgentStreamEvent::Limit(signal)) => Some(signal.clone()),
            LaneObservation::Provider(ModelRunOutcome::Limited(signal)) => Some(signal.clone()),
            _ => None,
        }
    }
}

pub struct SubscriptionLane;

impl ModelLaneAdapter for SubscriptionLane {
    fn lane(&self) -> ModelLane {
        ModelLane::SubscriptionCli
    }

    fn vendor(&self, profile: &AccountProfile) -> &'static str {
        match profile.tool {
            AccountToolKind::ClaudeCode => "anthropic",
            AccountToolKind::Codex => "openai",
            AccountToolKind::Antigravity => "google",
        }
    }

    fn version(&self, profile: &AccountProfile) -> &'static str {
        match profile.tool {
            AccountToolKind::ClaudeCode => crate::CLAUDE_CODE_CLI_VERSION,
            AccountToolKind::Codex => crate::CODEX_CLI_VERSION,
            AccountToolKind::Antigravity => crate::ANTIGRAVITY_CLI_VERSION,
        }
    }

    fn supports(&self, credential: &AccountCredentialReference) -> bool {
        matches!(credential, AccountCredentialReference::SubscriptionProfile)
    }

    fn prepare(
        &self,
        profile: &AccountProfile,
        model: &ModelField,
        request: &AgentLaunchRequest,
        profile_root: &Path,
    ) -> Result<LaneLaunch> {
        if !self.supports(&profile.credential) || !profile.enabled {
            return Err(rejected(AgentToolingRejection::ModelUnavailable));
        }
        if profile.tool == AccountToolKind::Antigravity {
            return injected_subscription_launch(profile.tool, model, request, &profile.id);
        }
        let directory = checked_profile_directory(profile_root, profile)?;
        let directory =
            directory.to_str().ok_or_else(|| rejected(AgentToolingRejection::PathRejected))?;
        subscription_launch(profile.tool, model, request, directory, &profile.id)
    }
}

pub fn injected_subscription_launch(
    tool: AccountToolKind,
    model: &ModelField,
    request: &AgentLaunchRequest,
    account: &AccountId,
) -> Result<LaneLaunch> {
    let directory = match tool {
        AccountToolKind::ClaudeCode => CLAUDE_GUEST_PROFILE,
        AccountToolKind::Codex => CODEX_GUEST_PROFILE,
        AccountToolKind::Antigravity => "",
    };
    subscription_launch(tool, model, request, directory, account)
}

fn subscription_launch(
    tool: AccountToolKind,
    model: &ModelField,
    request: &AgentLaunchRequest,
    directory: &str,
    account: &AccountId,
) -> Result<LaneLaunch> {
    let (key, driver): (Option<&str>, Box<dyn AgentCliDriver>) = match tool {
        AccountToolKind::ClaudeCode => {
            (Some(CLAUDE_CONFIG_DIR_KEY), Box::new(ClaudeCodeDriver::new(model.clone())))
        }
        AccountToolKind::Codex => {
            (Some(CODEX_HOME_KEY), Box::new(CodexDriver::new(model.clone(), None)))
        }
        AccountToolKind::Antigravity => (None, Box::new(AntigravityDriver::new(model.clone()))),
    };
    let environment = key
        .map(|key| (key.to_owned(), directory.to_owned()))
        .into_iter()
        .chain([(GUEST_EGRESS_ACCOUNT_KEY.to_owned(), account.as_str().to_owned())])
        .collect();
    let request = request.with_environment(environment)?;
    Ok(LaneLaunch::Subscription(driver.guest_launch(&request)?))
}

pub fn checked_profile_directory(root: &Path, profile: &AccountProfile) -> Result<PathBuf> {
    if !root.is_absolute()
        || root
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(rejected(AgentToolingRejection::PathRejected));
    }
    let directory = root.join(profile.directory_name());
    let metadata = std::fs::symlink_metadata(&directory)
        .map_err(|_| rejected(AgentToolingRejection::ModelUnavailable))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(rejected(AgentToolingRejection::PathRejected));
    }
    Ok(directory)
}

pub struct ApiKeyLane {
    endpoint: String,
    vendor: ModelVendor,
    account_endpoints: bool,
}

impl ApiKeyLane {
    pub fn new(endpoint: String, vendor: ModelVendor) -> Result<Self> {
        validate_api_model_endpoint(&endpoint)?;
        Ok(Self { endpoint, vendor, account_endpoints: false })
    }

    pub fn for_account_tools() -> Result<Self> {
        validate_api_model_endpoint(OPENAI_API_ENDPOINT)?;
        validate_api_model_endpoint(ANTHROPIC_API_ENDPOINT)?;
        Ok(Self {
            endpoint: OPENAI_API_ENDPOINT.to_owned(),
            vendor: ModelVendor::OpenAi,
            account_endpoints: true,
        })
    }

    fn selected_vendor(&self, profile: &AccountProfile) -> ModelVendor {
        if self.account_endpoints {
            match profile.tool {
                AccountToolKind::ClaudeCode => ModelVendor::Anthropic,
                AccountToolKind::Codex => ModelVendor::OpenAi,
                AccountToolKind::Antigravity => ModelVendor::Other,
            }
        } else {
            self.vendor
        }
    }
}

impl ModelLaneAdapter for ApiKeyLane {
    fn lane(&self) -> ModelLane {
        ModelLane::ApiKey
    }

    fn vendor(&self, profile: &AccountProfile) -> &'static str {
        match self.selected_vendor(profile) {
            ModelVendor::OpenAi => "openai",
            ModelVendor::Anthropic => "anthropic",
            ModelVendor::Other => "other",
        }
    }

    fn version(&self, _profile: &AccountProfile) -> &'static str {
        API_VERSION
    }

    fn supports(&self, credential: &AccountCredentialReference) -> bool {
        matches!(credential, AccountCredentialReference::ApiKey { .. })
    }

    fn prepare(
        &self,
        profile: &AccountProfile,
        model: &ModelField,
        request: &AgentLaunchRequest,
        _profile_root: &Path,
    ) -> Result<LaneLaunch> {
        let AccountCredentialReference::ApiKey { handle } = &profile.credential else {
            return Err(rejected(AgentToolingRejection::ModelUnavailable));
        };
        if !profile.enabled {
            return Err(rejected(AgentToolingRejection::ModelUnavailable));
        }
        profile.credential.validate().map_err(|reason| Error::AccountRegistry { reason })?;
        request.input().validate()?;
        if !request.supports_model(model) {
            return Err(rejected(AgentToolingRejection::ModelUnavailable));
        }
        Ok(LaneLaunch::ApiKey {
            endpoint: if self.account_endpoints && profile.tool == AccountToolKind::ClaudeCode {
                ANTHROPIC_API_ENDPOINT.to_owned()
            } else {
                self.endpoint.clone()
            },
            handle: handle.clone(),
            model: model.clone(),
            input: request.input().instructions().as_str().to_owned(),
            vendor: self.selected_vendor(profile),
        })
    }
}

pub struct LocalInferenceLane {
    provider: CodexLocalProvider,
}

impl LocalInferenceLane {
    pub fn new(provider: CodexLocalProvider) -> Self {
        Self { provider }
    }
}

impl ModelLaneAdapter for LocalInferenceLane {
    fn lane(&self) -> ModelLane {
        ModelLane::LocalInference
    }

    fn vendor(&self, _profile: &AccountProfile) -> &'static str {
        match self.provider {
            CodexLocalProvider::Ollama => "ollama",
            CodexLocalProvider::LmStudio => "lmstudio",
        }
    }

    fn version(&self, _profile: &AccountProfile) -> &'static str {
        LOCAL_VERSION
    }

    fn supports(&self, credential: &AccountCredentialReference) -> bool {
        matches!(credential, AccountCredentialReference::Endpoint { url } if url.starts_with("http://"))
    }

    fn health(&self, profile: &AccountProfile) -> Result<LaneHealth> {
        let AccountCredentialReference::Endpoint { url } = &profile.credential else {
            return Ok(LaneHealth::Unavailable);
        };
        LocalModelEndpoint::parse(url)?;
        Ok(if profile.enabled { LaneHealth::Ready } else { LaneHealth::Unavailable })
    }

    fn prepare(
        &self,
        profile: &AccountProfile,
        model: &ModelField,
        request: &AgentLaunchRequest,
        _profile_root: &Path,
    ) -> Result<LaneLaunch> {
        let AccountCredentialReference::Endpoint { url } = &profile.credential else {
            return Err(rejected(AgentToolingRejection::ModelUnavailable));
        };
        if !profile.enabled {
            return Err(rejected(AgentToolingRejection::ModelUnavailable));
        }
        request.input().validate()?;
        if !request.supports_model(model) {
            return Err(rejected(AgentToolingRejection::ModelUnavailable));
        }
        Ok(LaneLaunch::Local {
            endpoint: LocalModelEndpoint::parse(url)?,
            model: model.clone(),
            input: request.input().instructions().as_str().to_owned(),
        })
    }

    fn limit(&self, _observation: LaneObservation<'_>) -> Option<LimitSignal> {
        None
    }
}

pub struct LaneDispatch {
    pub lease: AccountLeaseGuard,
    pub lane: ModelLane,
    pub provenance: LaneProvenance,
    pub launch: LaneLaunch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneProvenance {
    pub account_id: AccountId,
    pub vendor: &'static str,
    pub model: String,
    pub version: &'static str,
}

pub struct LaneDispatcher {
    pool: Arc<AccountPool>,
    registry: AccountRegistry,
    adapters: Vec<Box<dyn ModelLaneAdapter>>,
    profile_root: PathBuf,
}

impl LaneDispatcher {
    pub fn new(
        pool: Arc<AccountPool>,
        registry: AccountRegistry,
        adapters: Vec<Box<dyn ModelLaneAdapter>>,
        profile_root: PathBuf,
    ) -> Result<Self> {
        registry.validate().map_err(|reason| Error::AccountRegistry { reason })?;
        if adapters.is_empty()
            || adapters.iter().enumerate().any(|(index, adapter)| {
                adapters[..index].iter().any(|prior| prior.lane() == adapter.lane())
            })
        {
            return Err(rejected(AgentToolingRejection::ProtocolRejected));
        }
        Ok(Self { pool, registry, adapters, profile_root })
    }

    pub fn dispatch(
        &self,
        package: &PoolPackage,
        model: &ModelField,
        request: &AgentLaunchRequest,
    ) -> Result<Option<LaneDispatch>> {
        let PoolAdmission::Leased(lease) = self.pool.acquire(package)? else { return Ok(None) };
        self.prepare_leased(
            package,
            model,
            request,
            AccountLeaseGuard::new(Arc::clone(&self.pool), lease),
        )
        .map(Some)
    }

    pub fn prepare_leased(
        &self,
        package: &PoolPackage,
        model: &ModelField,
        request: &AgentLaunchRequest,
        lease: AccountLeaseGuard,
    ) -> Result<LaneDispatch> {
        if lease.lease()?.run_id != package.run_id {
            return Err(rejected(AgentToolingRejection::ModelRejected));
        }
        let account = lease.leased_account()?;
        if !account.model_families.iter().any(|family| family == &package.model_family) {
            return Err(rejected(AgentToolingRejection::ModelRejected));
        }
        let profile = self
            .registry
            .accounts()
            .iter()
            .find(|profile| profile.id == account.credential_id)
            .ok_or(Error::invalid_agent_run(InvalidRequestSite::LeasedAccountProfileMissing))?;
        let adapter = self
            .adapters
            .iter()
            .find(|adapter| adapter.supports(&profile.credential))
            .ok_or_else(|| rejected(AgentToolingRejection::ModelUnavailable))?;
        if adapter.health(profile)? != LaneHealth::Ready {
            return Err(rejected(AgentToolingRejection::ModelUnavailable));
        }
        if !request.supports_model(model) {
            return Err(rejected(AgentToolingRejection::ModelRejected));
        }
        let launch = adapter.prepare(profile, model, request, &self.profile_root)?;
        let provenance = LaneProvenance {
            account_id: lease.lease()?.account_id.clone(),
            vendor: adapter.vendor(profile),
            model: model.as_str().to_owned(),
            version: adapter.version(profile),
        };
        self.pool.record_lane(
            lease.lease()?,
            adapter.lane(),
            provenance.vendor,
            &provenance.model,
            provenance.version,
        )?;
        Ok(LaneDispatch { lease, lane: adapter.lane(), provenance, launch })
    }
}
