use providers::oauth::config::{OAuthClientConfig, api_origin, web_origin};
use shared_types::provider::{
    ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderScopeProfile,
    ProviderSignInState, ProviderSignInStatus, ProviderTokenKind,
};
use shared_types::{TrackerConnection, TrackerSource};

use crate::copy;
use crate::model::form_focus::FieldFocus;

const TRACKER_ID_LIMIT: usize = 64;
const TRACKER_LABEL_LIMIT: usize = 128;
const TRACKER_SCHEME: &str = "https://";
const TRACKER_ID_SEPARATOR: char = '-';
const YOUTRACK_ID_PREFIX: &str = "youtrack";
const JIRA_ID_PREFIX: &str = "jira";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationKind {
    GitHub,
    GitLab,
    YouTrack,
    Jira,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntegrationTarget {
    Provider(ProviderKind),
    Tracker(TrackerSource),
}

impl IntegrationKind {
    const CYCLE: [Self; 4] = [Self::GitHub, Self::GitLab, Self::YouTrack, Self::Jira];

    pub fn of_provider(kind: ProviderKind) -> Self {
        match kind {
            ProviderKind::GitHub => Self::GitHub,
            ProviderKind::GitLab => Self::GitLab,
        }
    }

    fn target(self) -> IntegrationTarget {
        match self {
            Self::GitHub => IntegrationTarget::Provider(ProviderKind::GitHub),
            Self::GitLab => IntegrationTarget::Provider(ProviderKind::GitLab),
            Self::YouTrack => IntegrationTarget::Tracker(TrackerSource::YouTrack),
            Self::Jira => IntegrationTarget::Tracker(TrackerSource::Jira),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GitHub => copy::ACCOUNT_GITHUB,
            Self::GitLab => copy::ACCOUNT_GITLAB,
            Self::YouTrack => copy::ACCOUNT_YOUTRACK,
            Self::Jira => copy::ACCOUNT_JIRA,
        }
    }

    pub fn is_tracker(self) -> bool {
        matches!(self.target(), IntegrationTarget::Tracker(_))
    }

    pub fn fields(self) -> &'static [AccountField] {
        match self {
            Self::GitHub | Self::GitLab => &AccountField::PROVIDER,
            Self::YouTrack => &AccountField::YOUTRACK,
            Self::Jira => &AccountField::JIRA,
        }
    }

    fn next(self) -> Self {
        let position = Self::CYCLE.iter().position(|kind| *kind == self).map_or(0, |at| at + 1);
        Self::CYCLE[position % Self::CYCLE.len()]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackerRequest {
    pub connection: TrackerConnection,
    pub email: Option<String>,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountRequest {
    Provider(ProviderConnectRequest),
    Tracker(TrackerRequest),
}

fn tracker_connection(source: TrackerSource, base_url: &str) -> TrackerConnection {
    let host = base_url.trim_start_matches(TRACKER_SCHEME);
    let prefix = match source {
        TrackerSource::YouTrack => YOUTRACK_ID_PREFIX,
        TrackerSource::Jira => JIRA_ID_PREFIX,
    };
    let slug: String = host
        .chars()
        .map(
            |character| {
                if character.is_ascii_alphanumeric() { character } else { TRACKER_ID_SEPARATOR }
            },
        )
        .collect();
    TrackerConnection {
        connection_id: format!("{prefix}{TRACKER_ID_SEPARATOR}{slug}")
            .chars()
            .take(TRACKER_ID_LIMIT)
            .collect(),
        base_url: base_url.to_owned(),
        label: host.chars().take(TRACKER_LABEL_LIMIT).collect(),
        source,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountAction {
    Toggle,
    SignIn,
    CancelSignIn,
    OpenVerification,
    CopyCode,
    CycleKind,
    CycleScope,
    CycleDeployment,
    CycleTokenKind,
    Focus(AccountField),
    Submit,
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
}

impl AccountField {
    pub const ALL: [Self; 5] =
        [Self::ApiOrigin, Self::WebOrigin, Self::Token, Self::Proxy, Self::TrustedRoot];
    const PROVIDER: [Self; 5] = Self::ALL;
    const YOUTRACK: [Self; 2] = [Self::BaseUrl, Self::Token];
    const JIRA: [Self; 3] = [Self::BaseUrl, Self::Email, Self::Token];

    fn required(self) -> bool {
        !matches!(self, Self::Proxy | Self::TrustedRoot)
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
    focus: FieldFocus<AccountField>,
    api_origin: String,
    web_origin: String,
    token: String,
    proxy: String,
    trusted_root: String,
    base_url: String,
    email: String,
}

impl Default for AccountForm {
    fn default() -> Self {
        Self {
            visibility: Visibility::Auto,
            kind: IntegrationKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            token_kind: ProviderTokenKind::PersonalAccess,
            scope: ProviderScopeProfile::Full,
            focus: FieldFocus::default(),
            api_origin: api_origin(ProviderKind::GitHub).to_owned(),
            web_origin: web_origin(ProviderKind::GitHub).to_owned(),
            token: String::new(),
            proxy: String::new(),
            trusted_root: String::new(),
            base_url: String::new(),
            email: String::new(),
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
        self.visibility = if visible { Visibility::Closed } else { Visibility::Open };
        self.focus.set(None);
    }

    pub fn kind_label(&self) -> &'static str {
        self.kind.label()
    }

    pub fn integration(&self) -> IntegrationKind {
        self.kind
    }

    pub fn select_kind(&mut self, kind: IntegrationKind) {
        self.kind = kind;
        self.deployment = ProviderDeployment::Cloud;
        self.reset_origins();
        self.visibility = Visibility::Open;
        self.focus.set(None);
    }

    pub fn deployment_label(&self) -> &'static str {
        match self.deployment {
            ProviderDeployment::Cloud => copy::ACCOUNT_CLOUD,
            ProviderDeployment::SelfHosted => copy::ACCOUNT_SELF_HOSTED,
        }
    }

    pub fn token_kind_label(&self) -> &'static str {
        match self.token_kind {
            ProviderTokenKind::PersonalAccess => copy::TOKEN_PERSONAL,
            ProviderTokenKind::OAuth => copy::TOKEN_OAUTH,
        }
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

    pub fn focused(&self) -> Option<AccountField> {
        self.focus.current()
    }

    pub fn focus(&mut self, field: Option<AccountField>) {
        self.focus.set(field);
    }

    pub fn focus_next(&mut self) {
        self.focus.advance(self.kind.fields());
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
        }
    }

    pub fn cycle_kind(&mut self) {
        self.kind = self.kind.next();
        self.focus.set(None);
        self.reset_origins();
    }

    pub fn cycle_deployment(&mut self) {
        self.deployment = match self.deployment {
            ProviderDeployment::Cloud => ProviderDeployment::SelfHosted,
            ProviderDeployment::SelfHosted => ProviderDeployment::Cloud,
        };
        self.reset_origins();
    }

    pub fn cycle_token_kind(&mut self) {
        self.token_kind = match self.token_kind {
            ProviderTokenKind::PersonalAccess => ProviderTokenKind::OAuth,
            ProviderTokenKind::OAuth => ProviderTokenKind::PersonalAccess,
        };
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
        self.kind
            .fields()
            .iter()
            .copied()
            .find(|field| field.required() && self.text(*field).trim().is_empty())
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
                connection: tracker_connection(source, self.base_url.trim()),
                email: optional(&self.email),
                token: self.token.trim().to_owned(),
            }),
        })
    }

    pub fn clear_token(&mut self) {
        self.token.clear();
    }
}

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
