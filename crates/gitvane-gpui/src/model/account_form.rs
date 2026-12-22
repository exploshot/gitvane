use providers::oauth::config::{OAuthClientConfig, api_origin, web_origin};
use shared_errors::Error;
use shared_types::provider::{
    ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderScopeProfile,
    ProviderSignInState, ProviderSignInStatus, ProviderTokenKind,
};
use shared_types::{RepositoryTrackerBinding, TrackerConnection, TrackerSource};

use crate::copy;
use crate::element_ids::{ACCOUNT_SIGN_IN_GITHUB_ID, ACCOUNT_SIGN_IN_GITLAB_ID};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationKind {
    GitHub,
    GitLab,
    Forgejo,
    YouTrack,
    Jira,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntegrationTarget {
    Provider(ProviderKind),
    Tracker(TrackerSource),
}

impl IntegrationKind {
    pub fn of_provider(kind: ProviderKind) -> Self {
        match kind {
            ProviderKind::GitHub => Self::GitHub,
            ProviderKind::GitLab => Self::GitLab,
            ProviderKind::Forgejo => Self::Forgejo,
        }
    }

    fn target(self) -> IntegrationTarget {
        match self {
            Self::GitHub => IntegrationTarget::Provider(ProviderKind::GitHub),
            Self::GitLab => IntegrationTarget::Provider(ProviderKind::GitLab),
            Self::Forgejo => IntegrationTarget::Provider(ProviderKind::Forgejo),
            Self::YouTrack => IntegrationTarget::Tracker(TrackerSource::YouTrack),
            Self::Jira => IntegrationTarget::Tracker(TrackerSource::Jira),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GitHub => copy::ACCOUNT_GITHUB,
            Self::GitLab => copy::ACCOUNT_GITLAB,
            Self::Forgejo => copy::ACCOUNT_FORGEJO,
            Self::YouTrack => copy::ACCOUNT_YOUTRACK,
            Self::Jira => copy::ACCOUNT_JIRA,
        }
    }

    pub fn is_tracker(self) -> bool {
        matches!(self.target(), IntegrationTarget::Tracker(_))
    }

    pub const ALL: [Self; 5] =
        [Self::GitHub, Self::GitLab, Self::Forgejo, Self::YouTrack, Self::Jira];

    pub fn fields(self) -> &'static [AccountField] {
        match self {
            Self::GitHub | Self::GitLab | Self::Forgejo => &AccountField::PROVIDER,
            Self::YouTrack => &AccountField::YOUTRACK,
            Self::Jira => &AccountField::JIRA,
        }
    }
}

pub const DEPLOYMENTS: [ProviderDeployment; 2] =
    [ProviderDeployment::Cloud, ProviderDeployment::SelfHosted];
pub const TOKEN_KINDS: [ProviderTokenKind; 2] =
    [ProviderTokenKind::PersonalAccess, ProviderTokenKind::OAuth];

pub const fn sign_in_descriptor(kind: ProviderKind) -> Option<(&'static str, &'static str)> {
    match kind {
        ProviderKind::GitHub => Some((copy::ACCOUNT_SIGN_IN_GITHUB, ACCOUNT_SIGN_IN_GITHUB_ID)),
        ProviderKind::GitLab => Some((copy::ACCOUNT_SIGN_IN_GITLAB, ACCOUNT_SIGN_IN_GITLAB_ID)),
        ProviderKind::Forgejo => None,
    }
}

pub fn deployment_text(deployment: ProviderDeployment) -> &'static str {
    match deployment {
        ProviderDeployment::Cloud => copy::ACCOUNT_CLOUD,
        ProviderDeployment::SelfHosted => copy::ACCOUNT_SELF_HOSTED,
    }
}

pub fn token_kind_text(kind: ProviderTokenKind) -> &'static str {
    match kind {
        ProviderTokenKind::PersonalAccess => copy::TOKEN_PERSONAL,
        ProviderTokenKind::OAuth => copy::TOKEN_OAUTH,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountMenu {
    Kind,
    Deployment,
    TokenKind,
}

pub struct TrackerRequest {
    pub source: TrackerSource,
    pub base_url: String,
    pub email: Option<String>,
    pub token: Option<String>,
    pub label: Option<String>,
    pub connection_id: Option<String>,
}

pub enum AccountRequest {
    Provider(ProviderConnectRequest),
    Tracker(TrackerRequest),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountAction {
    Toggle,
    SignIn(ProviderKind),
    CancelSignIn,
    OpenVerification,
    CopyCode,
    CycleScope,
    SetMenu(Option<AccountMenu>),
    PickKind(IntegrationKind),
    PickDeployment(ProviderDeployment),
    PickTokenKind(ProviderTokenKind),
    Edit(AccountField, String),
    Submit,
    CancelEdit,
    ConnectTracker,
    BindPrefixes,
    ClearPrefixes,
    RemoveRemaining,
    ConnectGitVane,
    CancelGitVane,
    DisconnectGitVane,
    OpenGitVaneVerification,
    CopyGitVaneCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountField {
    ApiOrigin,
    WebOrigin,
    Token,
    Proxy,
    TrustedRoot,
    BaseUrl,
    Email,
    Label,
    Prefixes,
}

impl AccountField {
    pub const ALL: [Self; 5] =
        [Self::ApiOrigin, Self::WebOrigin, Self::Token, Self::Proxy, Self::TrustedRoot];
    const PROVIDER: [Self; 5] = Self::ALL;
    const YOUTRACK: [Self; 3] = [Self::Label, Self::BaseUrl, Self::Token];
    const JIRA: [Self; 4] = [Self::Label, Self::BaseUrl, Self::Email, Self::Token];

    fn required(self, editing: bool) -> bool {
        !matches!(self, Self::Proxy | Self::TrustedRoot | Self::Label | Self::Prefixes)
            && !(editing && self.keeps_stored_when_empty())
    }

    pub fn keeps_stored_when_empty(self) -> bool {
        matches!(self, Self::Token | Self::Email)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ApiOrigin => copy::ACCOUNT_API_ORIGIN,
            Self::WebOrigin => copy::ACCOUNT_WEB_ORIGIN,
            Self::Token => copy::ACCOUNT_TOKEN,
            Self::Proxy => copy::ACCOUNT_PROXY,
            Self::TrustedRoot => copy::ACCOUNT_TRUSTED_ROOT,
            Self::BaseUrl => copy::ACCOUNT_BASE_URL,
            Self::Email => copy::ACCOUNT_EMAIL,
            Self::Label => copy::ACCOUNT_LABEL,
            Self::Prefixes => copy::ACCOUNT_PREFIXES,
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::ApiOrigin => copy::ACCOUNT_API_ORIGIN_PLACEHOLDER,
            Self::WebOrigin => copy::ACCOUNT_WEB_ORIGIN_PLACEHOLDER,
            Self::Token => copy::ACCOUNT_TOKEN_PLACEHOLDER,
            Self::Proxy => copy::ACCOUNT_PROXY_PLACEHOLDER,
            Self::TrustedRoot => copy::ACCOUNT_TRUSTED_ROOT_PLACEHOLDER,
            Self::BaseUrl => copy::ACCOUNT_BASE_URL_PLACEHOLDER,
            Self::Email => copy::ACCOUNT_EMAIL_PLACEHOLDER,
            Self::Label => copy::ACCOUNT_LABEL_PLACEHOLDER,
            Self::Prefixes => copy::ACCOUNT_PREFIXES_PLACEHOLDER,
        }
    }

    pub fn multiline(self) -> bool {
        self == Self::TrustedRoot
    }

    pub fn masked(self) -> bool {
        self == Self::Token
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Visibility {
    #[default]
    Auto,
    Open,
    Closed,
}

pub struct AccountForm {
    visibility: Visibility,
    kind: IntegrationKind,
    deployment: ProviderDeployment,
    token_kind: ProviderTokenKind,
    scope: ProviderScopeProfile,
    api_origin: String,
    web_origin: String,
    token: String,
    proxy: String,
    trusted_root: String,
    base_url: String,
    email: String,
    label: String,
    prefixes: String,
    editing: Option<String>,
    menu: Option<AccountMenu>,
}

impl Default for AccountForm {
    fn default() -> Self {
        Self {
            visibility: Visibility::Auto,
            kind: IntegrationKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            token_kind: ProviderTokenKind::PersonalAccess,
            scope: ProviderScopeProfile::Full,
            api_origin: api_origin(ProviderKind::GitHub).to_owned(),
            web_origin: web_origin(ProviderKind::GitHub).to_owned(),
            token: String::new(),
            proxy: String::new(),
            trusted_root: String::new(),
            base_url: String::new(),
            email: String::new(),
            label: String::new(),
            prefixes: String::new(),
            editing: None,
            menu: None,
        }
    }
}

impl AccountForm {
    pub fn visible(&self, no_accounts: bool) -> bool {
        match self.visibility {
            Visibility::Auto => no_accounts,
            Visibility::Open => true,
            Visibility::Closed => false,
        }
    }

    pub fn toggle(&mut self, visible: bool) {
        let visible = visible && !self.kind.is_tracker();
        if self.kind.is_tracker() {
            self.select_kind(IntegrationKind::GitHub);
        }
        self.visibility = if visible { Visibility::Closed } else { Visibility::Open };
        self.token.clear();
        self.menu = None;
        self.clear_edit();
    }

    fn clear_edit(&mut self) {
        self.editing = None;
        self.label.clear();
        self.prefixes.clear();
    }

    pub fn begin_edit(
        &mut self,
        connection: &TrackerConnection,
        binding: Option<&RepositoryTrackerBinding>,
    ) {
        self.kind = match connection.source {
            TrackerSource::YouTrack => IntegrationKind::YouTrack,
            TrackerSource::Jira => IntegrationKind::Jira,
        };
        self.deployment = ProviderDeployment::Cloud;
        self.reset_origins();
        self.label = connection.label.clone();
        self.base_url = connection.base_url.clone();
        self.email.clear();
        self.token.clear();
        self.prefixes.clear();
        if let Some(binding) = binding {
            self.prefixes = binding.prefixes.join(copy::REPO_SETTINGS_PREFIX_SEPARATOR);
        }
        self.editing = Some(connection.connection_id.clone());
        self.menu = None;
        self.visibility = Visibility::Open;
    }

    pub fn prefill_email(
        &mut self,
        connection_id: &str,
        loaded: Result<Option<String>, Error>,
    ) -> Result<(), Error> {
        if let Some(email) = loaded?
            && self.editing.as_deref() == Some(connection_id)
            && self.email.is_empty()
        {
            self.email = email;
        }
        Ok(())
    }

    pub fn close(&mut self) {
        *self = Self { visibility: Visibility::Closed, ..Self::default() };
    }

    pub fn editing(&self) -> Option<&str> {
        self.editing.as_deref()
    }

    pub fn prefix_binding(&self) -> bool {
        self.editing.is_some()
    }

    pub fn prefix_keys(&self) -> Vec<String> {
        self.prefixes
            .split(',')
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_owned)
            .collect()
    }

    pub fn menu(&self) -> Option<AccountMenu> {
        self.menu
    }

    pub fn set_menu(&mut self, menu: Option<AccountMenu>) {
        self.menu = menu;
    }

    pub fn connect_tracker(&mut self) {
        self.select_kind(IntegrationKind::YouTrack);
        self.base_url.clear();
        self.email.clear();
    }

    pub fn kind_label(&self) -> &'static str {
        self.kind.label()
    }

    pub fn integration(&self) -> IntegrationKind {
        self.kind
    }

    pub fn select_kind(&mut self, kind: IntegrationKind) {
        self.clear_edit();
        self.menu = None;
        self.kind = kind;
        self.token.clear();
        self.deployment = ProviderDeployment::Cloud;
        self.reset_origins();
        self.visibility = Visibility::Open;
    }

    pub fn deployment_label(&self) -> &'static str {
        deployment_text(self.deployment)
    }

    pub fn token_kind_label(&self) -> &'static str {
        token_kind_text(self.token_kind)
    }

    pub fn scope(&self) -> ProviderScopeProfile {
        self.scope
    }

    pub fn scope_label(&self) -> &'static str {
        match self.scope {
            ProviderScopeProfile::Full => copy::ACCOUNT_SCOPE_FULL,
            ProviderScopeProfile::ReadOnly => copy::ACCOUNT_SCOPE_READ_ONLY,
        }
    }

    pub fn cycle_scope(&mut self) {
        self.scope = match self.scope {
            ProviderScopeProfile::Full => ProviderScopeProfile::ReadOnly,
            ProviderScopeProfile::ReadOnly => ProviderScopeProfile::Full,
        };
    }

    pub fn text(&self, field: AccountField) -> &str {
        match field {
            AccountField::ApiOrigin => &self.api_origin,
            AccountField::WebOrigin => &self.web_origin,
            AccountField::Token => &self.token,
            AccountField::Proxy => &self.proxy,
            AccountField::TrustedRoot => &self.trusted_root,
            AccountField::BaseUrl => &self.base_url,
            AccountField::Email => &self.email,
            AccountField::Label => &self.label,
            AccountField::Prefixes => &self.prefixes,
        }
    }

    pub fn set_text(&mut self, field: AccountField, text: String) {
        match field {
            AccountField::ApiOrigin => self.api_origin = text,
            AccountField::WebOrigin => self.web_origin = text,
            AccountField::Token => self.token = text,
            AccountField::Proxy => self.proxy = text,
            AccountField::TrustedRoot => self.trusted_root = text,
            AccountField::BaseUrl => self.base_url = text,
            AccountField::Email => self.email = text,
            AccountField::Label => self.label = text,
            AccountField::Prefixes => self.prefixes = text,
        }
    }

    pub fn pick_deployment(&mut self, deployment: ProviderDeployment) {
        self.deployment = deployment;
        self.menu = None;
        self.reset_origins();
    }

    pub fn pick_token_kind(&mut self, kind: ProviderTokenKind) {
        self.token_kind = kind;
        self.menu = None;
    }

    fn reset_origins(&mut self) {
        let (api, web) = match (self.deployment, self.kind.target()) {
            (ProviderDeployment::Cloud, IntegrationTarget::Provider(kind)) => {
                (api_origin(kind), web_origin(kind))
            }
            _ => ("", ""),
        };
        self.api_origin = api.to_owned();
        self.web_origin = web.to_owned();
    }

    pub fn missing(&self) -> Option<AccountField> {
        self.kind.fields().iter().copied().find(|field| {
            field.required(self.editing.is_some()) && self.text(*field).trim().is_empty()
        })
    }

    pub fn request(&self) -> Result<AccountRequest, AccountField> {
        if let Some(field) = self.missing() {
            return Err(field);
        }
        let optional = |text: &str| {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        };
        Ok(match self.kind.target() {
            IntegrationTarget::Provider(kind) => AccountRequest::Provider(ProviderConnectRequest {
                kind,
                deployment: self.deployment,
                api_origin: self.api_origin.trim().to_owned(),
                web_origin: self.web_origin.trim().to_owned(),
                token: self.token.trim().to_owned(),
                token_kind: self.token_kind,
                proxy: optional(&self.proxy),
                trusted_root_pem: optional(&self.trusted_root),
            }),
            IntegrationTarget::Tracker(source) => AccountRequest::Tracker(TrackerRequest {
                source,
                base_url: self.base_url.trim().to_owned(),
                email: optional(&self.email),
                token: optional(&self.token),
                label: optional(&self.label),
                connection_id: self.editing.clone(),
            }),
        })
    }

    pub fn clear_token(&mut self) {
        self.token.clear();
    }
}

pub const SIGN_IN_KINDS: [ProviderKind; 2] = [ProviderKind::GitHub, ProviderKind::GitLab];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInAvailability {
    Ready,
    Starting,
    NotConfigured,
}

impl SignInAvailability {
    pub fn of(kind: ProviderKind, starting: bool) -> Self {
        if OAuthClientConfig::resolve(kind).is_err() {
            Self::NotConfigured
        } else if starting {
            Self::Starting
        } else {
            Self::Ready
        }
    }

    pub fn startable(self) -> bool {
        self == Self::Ready
    }
}

pub fn sign_in_finished(state: ProviderSignInState) -> bool {
    matches!(
        state,
        ProviderSignInState::Connected
            | ProviderSignInState::Cancelled
            | ProviderSignInState::Expired
            | ProviderSignInState::Denied
            | ProviderSignInState::Failed
    )
}

pub fn sign_in_line(state: ProviderSignInState) -> Option<&'static str> {
    match state {
        ProviderSignInState::Opening => Some(copy::ACCOUNT_SIGN_IN_OPENING),
        ProviderSignInState::Waiting => Some(copy::ACCOUNT_SIGN_IN_WAITING),
        ProviderSignInState::Exchanging => Some(copy::ACCOUNT_SIGN_IN_EXCHANGING),
        _ => None,
    }
}

pub fn sign_in_failure_detail(status: &ProviderSignInStatus) -> String {
    match &status.failure {
        Some(failure) => failure.message.clone(),
        None => copy::sign_in_failure(status.state).to_owned(),
    }
}
