use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use shared_errors::{AgentToolingRejection, Error, InvalidRequestSite, ModelKeyRefusal, Result};
use shared_types::account_registry::{
    ACCOUNT_ENDPOINT_SCHEME_PREFIX, AccountCredentialReference, AccountId, AccountProfile,
    AccountRegistry, AccountToolKind,
};
use shared_types::agent_tooling::{ModelField, ModelLane};

use crate::cli_driver::{
    CLAUDE_CONFIG_DIR_KEY, CLAUDE_ENV_KEY, CODEX_ENV_KEY, CODEX_HOME_KEY, GUEST_EGRESS_ACCOUNT_KEY,
    GUEST_KEY_PLACEHOLDER, RelayTarget, cli_driver_for,
};
use crate::microvm::session::{CLAUDE_GUEST_PROFILE, CODEX_GUEST_PROFILE};
use crate::vendor_auth_probe::CLAUDE_CREDENTIAL_FILE;
use crate::{
    AccountLeaseGuard, AccountPool, AgentLaunchRequest, GuestCommandSpec, PoolAdmission,
    PoolPackage,
};

const ANTHROPIC_VENDOR: &str = "anthropic";
const OPENAI_VENDOR: &str = "openai";
const GOOGLE_VENDOR: &str = "google";
const OTHER_VENDOR: &str = "other";

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneHealth {
    Ready,
    Unavailable,
}

pub enum LaneLaunch {
    Subscription(GuestCommandSpec),
    ApiKey { command: GuestCommandSpec, model_host: String },
}

impl LaneLaunch {
    pub fn command(&self) -> &GuestCommandSpec {
        match self {
            Self::Subscription(command) | Self::ApiKey { command, .. } => command,
        }
    }

    pub fn with_command(self, command: GuestCommandSpec) -> Self {
        match self {
            Self::Subscription(_) => Self::Subscription(command),
            Self::ApiKey { model_host, .. } => Self::ApiKey { command, model_host },
        }
    }

    pub fn model_host(&self) -> Option<&str> {
        match self {
            Self::Subscription(_) => None,
            Self::ApiKey { model_host, .. } => Some(model_host),
        }
    }
}

pub trait ModelLaneAdapter: Send + Sync {
    fn lane(&self) -> ModelLane;
    fn vendor(&self, profile: &AccountProfile) -> &'static str;
    fn supports(&self, credential: &AccountCredentialReference) -> bool;
    fn health(&self, profile: &AccountProfile) -> LaneHealth {
        if profile.enabled && self.supports(&profile.credential) {
            LaneHealth::Ready
        } else {
            LaneHealth::Unavailable
        }
    }
    fn prepare(
        &self,
        profile: &AccountProfile,
        model: &ModelField,
        request: &AgentLaunchRequest,
        profile_root: &Path,
    ) -> Result<LaneLaunch>;
}

fn tool_vendor(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => ANTHROPIC_VENDOR,
        AccountToolKind::Codex => OPENAI_VENDOR,
        AccountToolKind::Antigravity => GOOGLE_VENDOR,
    }
}

fn tool_version(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => crate::CLAUDE_CODE_CLI_VERSION,
        AccountToolKind::Codex => crate::CODEX_CLI_VERSION,
        AccountToolKind::Antigravity => crate::ANTIGRAVITY_CLI_VERSION,
    }
}

pub struct SubscriptionLane;

impl ModelLaneAdapter for SubscriptionLane {
    fn lane(&self) -> ModelLane {
        ModelLane::SubscriptionCli
    }

    fn vendor(&self, profile: &AccountProfile) -> &'static str {
        tool_vendor(profile.tool)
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
        if needs_sign_in_on_this_computer(profile, profile_root)
            && !matches!(request.relay(), RelayTarget::Host { .. })
            && cfg!(target_os = "macos")
        {
            return Err(Error::ModelSignInHostOnly);
        }
        let directory =
            directory.to_str().ok_or_else(|| rejected(AgentToolingRejection::PathRejected))?;
        subscription_launch(profile.tool, model, request, directory, &profile.id)
    }
}

pub fn needs_sign_in_on_this_computer(profile: &AccountProfile, profile_root: &Path) -> bool {
    profile.tool == AccountToolKind::ClaudeCode
        && matches!(profile.credential, AccountCredentialReference::SubscriptionProfile)
        && !profile_root.join(profile.directory_name()).join(CLAUDE_CREDENTIAL_FILE).is_file()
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
    let key = match tool {
        AccountToolKind::ClaudeCode => Some(CLAUDE_CONFIG_DIR_KEY),
        AccountToolKind::Codex => Some(CODEX_HOME_KEY),
        AccountToolKind::Antigravity => None,
    };
    let environment = key
        .map(|key| (key.to_owned(), directory.to_owned()))
        .into_iter()
        .chain([(GUEST_EGRESS_ACCOUNT_KEY.to_owned(), account.as_str().to_owned())])
        .collect();
    let request = request.with_environment(environment)?;
    Ok(LaneLaunch::Subscription(cli_driver_for(tool, model).guest_launch(&request)?))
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

const KEY_PROFILE_DIRECTORY_MODE: u32 = 0o700;

pub fn ensure_key_profile_directory(root: &Path, profile: &AccountProfile) -> Result<PathBuf> {
    if !root.is_absolute()
        || root
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(rejected(AgentToolingRejection::PathRejected));
    }
    let directory = root.join(profile.directory_name());
    match std::fs::symlink_metadata(&directory) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(&directory)
                .map_err(|_| rejected(AgentToolingRejection::ModelUnavailable))?;
            std::fs::set_permissions(
                &directory,
                std::fs::Permissions::from_mode(KEY_PROFILE_DIRECTORY_MODE),
            )
            .map_err(|_| rejected(AgentToolingRejection::ModelUnavailable))?;
        }
        Err(_) => return Err(rejected(AgentToolingRejection::ModelUnavailable)),
    }
    checked_profile_directory(root, profile)
}

pub struct ApiKeyLane {
    openai_keys: bool,
}

impl ApiKeyLane {
    pub fn new(openai_keys: bool) -> Self {
        Self { openai_keys }
    }
}

impl ModelLaneAdapter for ApiKeyLane {
    fn lane(&self) -> ModelLane {
        ModelLane::ApiKey
    }

    fn vendor(&self, profile: &AccountProfile) -> &'static str {
        match &profile.credential {
            AccountCredentialReference::OpenAiCompatible { .. } => OTHER_VENDOR,
            _ => tool_vendor(profile.tool),
        }
    }

    fn supports(&self, credential: &AccountCredentialReference) -> bool {
        credential.key_handle().is_some()
    }

    fn health(&self, profile: &AccountProfile) -> LaneHealth {
        if profile.enabled
            && self.supports(&profile.credential)
            && (self.openai_keys || !profile.uses_openai_key())
        {
            LaneHealth::Ready
        } else {
            LaneHealth::Unavailable
        }
    }

    fn prepare(
        &self,
        profile: &AccountProfile,
        model: &ModelField,
        request: &AgentLaunchRequest,
        _profile_root: &Path,
    ) -> Result<LaneLaunch> {
        if self.health(profile) != LaneHealth::Ready {
            return Err(rejected(AgentToolingRejection::ModelUnavailable));
        }
        let key = match profile.tool {
            AccountToolKind::ClaudeCode => CLAUDE_ENV_KEY,
            AccountToolKind::Codex => CODEX_ENV_KEY,
            AccountToolKind::Antigravity => {
                return Err(rejected(AgentToolingRejection::ModelUnavailable));
            }
        };
        let environment = vec![
            (key.to_owned(), GUEST_KEY_PLACEHOLDER.to_owned()),
            (GUEST_EGRESS_ACCOUNT_KEY.to_owned(), profile.id.as_str().to_owned()),
        ];
        let command = match &profile.credential {
            AccountCredentialReference::OpenAiCompatible { model, .. } => {
                let model = ModelField::new(model.clone())?;
                let input = request.input().clone().with_provider_model(model.clone());
                let request = AgentLaunchRequest::new(input, vec![model.clone()], environment)?
                    .with_relay(request.relay().clone());
                cli_driver_for(profile.tool, &model).guest_launch(&request)?
            }
            _ => cli_driver_for(profile.tool, model)
                .guest_launch(&request.with_environment(environment)?)?,
        };
        let model_host = profile
            .credential
            .service_url(profile.tool)
            .and_then(|url| url.strip_prefix(ACCOUNT_ENDPOINT_SCHEME_PREFIX)?.split('/').next())
            .ok_or_else(|| rejected(AgentToolingRejection::ModelUnavailable))?
            .to_owned();
        Ok(LaneLaunch::ApiKey { command, model_host })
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
        if profile.needs_choice() && package.pin.as_ref() != Some(&account.id) {
            return Err(Error::ModelKeyRefused { reason: ModelKeyRefusal::NotChosen });
        }
        let adapter = self
            .adapters
            .iter()
            .find(|adapter| adapter.supports(&profile.credential))
            .ok_or_else(|| rejected(AgentToolingRejection::ModelUnavailable))?;
        if adapter.health(profile) != LaneHealth::Ready {
            return Err(rejected(AgentToolingRejection::ModelUnavailable));
        }
        if !request.supports_model(model) {
            return Err(rejected(AgentToolingRejection::ModelRejected));
        }
        let launch = adapter.prepare(profile, model, request, &self.profile_root)?;
        let launched_model = match launch.command().input.provider_model() {
            Some(launched) => launched,
            None => model,
        };
        let provenance = LaneProvenance {
            account_id: lease.lease()?.account_id.clone(),
            vendor: adapter.vendor(profile),
            model: launched_model.as_str().to_owned(),
            version: tool_version(profile.tool),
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
