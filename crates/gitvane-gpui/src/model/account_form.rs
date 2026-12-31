use crate::symbols;
use providers::oauth::config::{OAuthClientConfig, api_origin, web_origin};
use providers::transport::origin::{FORGEJO_REST_SUFFIX, GHES_REST_SUFFIX, GITLAB_REST_SUFFIX};
use shared_errors::Error;
use shared_types::provider::{
    ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderScopeProfile,
    ProviderSignInState, ProviderSignInStatus, ProviderTokenKind,
};
use shared_types::{TrackerConnection, TrackerSource};
use team_docs::Zeroizing;

use crate::copy;
use crate::element_ids::{ACCOUNT_SIGN_IN_GITHUB_ID, ACCOUNT_SIGN_IN_GITLAB_ID};
use crate::model::without_credentials;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationTarget {
    Provider(ProviderKind),
    Tracker(TrackerSource),
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum IntegrationKind {
        GitHub => (
            copy::ACCOUNT_GITHUB.as_str(),
            IntegrationTarget::Provider(ProviderKind::GitHub),
            &AccountField::PROVIDER,
        ),
        GitLab => (
            copy::ACCOUNT_GITLAB.as_str(),
            IntegrationTarget::Provider(ProviderKind::GitLab),
            &AccountField::PROVIDER,
        ),
        Forgejo => (
            copy::ACCOUNT_FORGEJO.as_str(),
            IntegrationTarget::Provider(ProviderKind::Forgejo),
            &AccountField::PROVIDER,
        ),
        YouTrack => (
            copy::ACCOUNT_YOUTRACK.as_str(),
            IntegrationTarget::Tracker(TrackerSource::YouTrack),
            &AccountField::YOUTRACK,
        ),
        Jira => (
            copy::ACCOUNT_JIRA.as_str(),
            IntegrationTarget::Tracker(TrackerSource::Jira),
            &AccountField::JIRA,
        ),
    }
    label: &'static str = 0;
    target: IntegrationTarget = 1;
    fields: &'static [AccountField] = 2;
}

impl IntegrationKind {
    pub fn of_provider(kind: ProviderKind) -> Self {
        match kind {
            ProviderKind::GitHub => Self::GitHub,
            ProviderKind::GitLab => Self::GitLab,
            ProviderKind::Forgejo => Self::Forgejo,
        }
    }

    pub fn is_tracker(self) -> bool {
        matches!(self.target(), IntegrationTarget::Tracker(_))
    }

    pub const ALL: [Self; 5] =
        [Self::GitHub, Self::GitLab, Self::Forgejo, Self::YouTrack, Self::Jira];
}

const URL_PATH_SEPARATOR: char = '/';

fn rest_suffix(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::GitHub => GHES_REST_SUFFIX,
        ProviderKind::GitLab => GITLAB_REST_SUFFIX,
        ProviderKind::Forgejo => FORGEJO_REST_SUFFIX,
    }
}

pub const DEPLOYMENTS: [ProviderDeployment; 2] =
    [ProviderDeployment::Cloud, ProviderDeployment::SelfHosted];
pub const TOKEN_KINDS: [ProviderTokenKind; 2] =
    [ProviderTokenKind::PersonalAccess, ProviderTokenKind::OAuth];
pub const SCOPES: [ProviderScopeProfile; 2] =
    [ProviderScopeProfile::Full, ProviderScopeProfile::ReadOnly];

pub fn sign_in_descriptor(kind: ProviderKind) -> Option<(&'static str, &'static str)> {
    match kind {
        ProviderKind::GitHub => {
            Some((copy::ACCOUNT_SIGN_IN_GITHUB.as_str(), ACCOUNT_SIGN_IN_GITHUB_ID))
        }
        ProviderKind::GitLab => {
            Some((copy::ACCOUNT_SIGN_IN_GITLAB.as_str(), ACCOUNT_SIGN_IN_GITLAB_ID))
        }
        ProviderKind::Forgejo => None,
    }
}

pub fn deployment_text(deployment: ProviderDeployment) -> ::texts::Text {
    match deployment {
        ProviderDeployment::Cloud => copy::ACCOUNT_CLOUD,
        ProviderDeployment::SelfHosted => copy::ACCOUNT_SELF_HOSTED,
    }
}

pub fn token_kind_text(kind: ProviderTokenKind) -> ::texts::Text {
    match kind {
        ProviderTokenKind::PersonalAccess => copy::TOKEN_PERSONAL,
        ProviderTokenKind::OAuth => copy::TOKEN_OAUTH,
    }
}

pub fn scope_text(scope: ProviderScopeProfile) -> ::texts::Text {
    match scope {
        ProviderScopeProfile::Full => copy::ACCOUNT_SCOPE_FULL,
        ProviderScopeProfile::ReadOnly => copy::ACCOUNT_SCOPE_READ_ONLY,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AccountTab {
    #[default]
    SignIn,
    Token,
}

pub const ACCOUNT_TABS: [AccountTab; 2] = [AccountTab::SignIn, AccountTab::Token];

pub fn account_tab_text(tab: AccountTab) -> ::texts::Text {
    match tab {
        AccountTab::SignIn => copy::MODEL_ACTION_SIGN_IN,
        AccountTab::Token => copy::ACCOUNT_TAB_TOKEN,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountMenu {
    Kind,
    Deployment,
    TokenKind,
    Scope,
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
    SignIn(ProviderKind),
    CancelSignIn,
    OpenVerification,
    CopyCode,
    SetMenu(Option<AccountMenu>),
    PickTab(AccountTab),
    PickKind(IntegrationKind),
    PickDeployment(ProviderDeployment),
    PickTokenKind(ProviderTokenKind),
    PickScope(ProviderScopeProfile),
    Edit(AccountField, String),
    Submit,
    Close,
    RemoveRemaining,
    ConnectGitVane,
    CancelGitVane,
    DisconnectGitVane,
    OpenGitVaneVerification,
    CopyGitVaneCode,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum AccountField {
        ApiOrigin => (copy::ACCOUNT_API_ORIGIN.as_str(), symbols::ACCOUNT_API_ORIGIN_PLACEHOLDER),
        WebOrigin => (copy::ACCOUNT_WEB_ORIGIN.as_str(), symbols::ACCOUNT_WEB_ORIGIN_PLACEHOLDER),
        Token => (copy::ACCOUNT_TOKEN.as_str(), copy::ACCOUNT_TOKEN_PLACEHOLDER.as_str()),
        Proxy => (copy::ACCOUNT_PROXY.as_str(), copy::ACCOUNT_PROXY_PLACEHOLDER.as_str()),
        TrustedRoot => (copy::ACCOUNT_TRUSTED_ROOT.as_str(), copy::ACCOUNT_TRUSTED_ROOT_PLACEHOLDER.as_str()),
        BaseUrl => (copy::ACCOUNT_BASE_URL.as_str(), symbols::ACCOUNT_BASE_URL_PLACEHOLDER),
        Email => (copy::ACCOUNT_EMAIL.as_str(), copy::ACCOUNT_EMAIL_PLACEHOLDER.as_str()),
        Label => (copy::ACCOUNT_LABEL.as_str(), copy::ACCOUNT_LABEL_PLACEHOLDER.as_str()),
    }
    label: &'static str = 0;
    placeholder: &'static str = 1;
}

impl AccountField {
    pub const ALL: [Self; 5] =
        [Self::WebOrigin, Self::ApiOrigin, Self::Token, Self::Proxy, Self::TrustedRoot];
    const PROVIDER: [Self; 5] = Self::ALL;
    const YOUTRACK: [Self; 3] = [Self::Label, Self::BaseUrl, Self::Token];
    const JIRA: [Self; 4] = [Self::Label, Self::BaseUrl, Self::Email, Self::Token];

    fn required(self, editing: bool) -> bool {
        !matches!(self, Self::Proxy | Self::TrustedRoot | Self::Label)
            && !(editing && self.keeps_stored_when_empty())
    }

    pub fn keeps_stored_when_empty(self) -> bool {
        matches!(self, Self::Token | Self::Email)
    }

    pub fn multiline(self) -> bool {
        self == Self::TrustedRoot
    }

    pub fn masked(self) -> bool {
        self == Self::Token
    }
}

pub struct AccountForm {
    open: bool,
    kind: IntegrationKind,
    deployment: ProviderDeployment,
    token_kind: ProviderTokenKind,
    scope: ProviderScopeProfile,
    api_origin: String,
    web_origin: String,
    token: Zeroizing<String>,
    proxy: String,
    trusted_root: String,
    base_url: String,
    email: String,
    label: String,
    editing: Option<String>,
    pub menu: Option<AccountMenu>,
    tab: AccountTab,
}

impl Default for AccountForm {
    fn default() -> Self {
        Self {
            open: false,
            kind: IntegrationKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            token_kind: ProviderTokenKind::PersonalAccess,
            scope: ProviderScopeProfile::Full,
            api_origin: api_origin(ProviderKind::GitHub).to_owned(),
            web_origin: web_origin(ProviderKind::GitHub).to_owned(),
            token: Zeroizing::default(),
            proxy: String::new(),
            trusted_root: String::new(),
            base_url: String::new(),
            email: String::new(),
            label: String::new(),
            editing: None,
            menu: None,
            tab: AccountTab::default(),
        }
    }
}

impl AccountForm {
    pub fn is_open(&self) -> bool {
        self.open
    }

    fn clear_edit(&mut self) {
        self.editing = None;
        self.label.clear();
    }

    pub fn begin_edit(&mut self, connection: &TrackerConnection) {
        self.kind = match connection.source {
            TrackerSource::YouTrack => IntegrationKind::YouTrack,
            TrackerSource::Jira => IntegrationKind::Jira,
        };
        self.deployment = ProviderDeployment::Cloud;
        self.reset_origins();
        self.label = connection.label.clone();
        self.base_url = connection.base_url.clone();
        self.email.clear();
        self.clear_token();
        self.editing = Some(connection.connection_id.clone());
        self.menu = None;
        self.open = true;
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
        *self = Self::default();
    }

    pub fn editing(&self) -> Option<&str> {
        self.editing.as_deref()
    }

    pub fn tab(&self) -> AccountTab {
        self.tab
    }

    pub fn pick_tab(&mut self, tab: AccountTab) {
        self.tab = tab;
        self.menu = None;
    }

    pub fn asked_fields(&self) -> impl Iterator<Item = AccountField> {
        let hosted = self.deployment == ProviderDeployment::Cloud && !self.kind.is_tracker();
        self.kind.fields().iter().copied().filter(move |field| {
            !(hosted && matches!(field, AccountField::ApiOrigin | AccountField::WebOrigin))
        })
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
        let self_hosted = self.deployment == ProviderDeployment::SelfHosted
            && !self.kind.is_tracker()
            && !kind.is_tracker();
        self.following_web(|form| form.kind = kind);
        self.clear_token();
        if !self_hosted {
            self.deployment = ProviderDeployment::Cloud;
            self.reset_origins();
        }
        self.open = true;
    }

    pub fn deployment_label(&self) -> &'static str {
        deployment_text(self.deployment).as_str()
    }

    pub fn token_kind_label(&self) -> &'static str {
        token_kind_text(self.token_kind).as_str()
    }

    pub fn scope(&self) -> ProviderScopeProfile {
        self.scope
    }

    pub fn scope_label(&self) -> &'static str {
        scope_text(self.scope).as_str()
    }

    pub fn pick_scope(&mut self, scope: ProviderScopeProfile) {
        self.scope = scope;
        self.menu = None;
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
        }
    }

    pub fn set_text(&mut self, field: AccountField, text: String) {
        match field {
            AccountField::ApiOrigin => self.api_origin = text,
            AccountField::WebOrigin => self.following_web(|form| form.web_origin = text),
            AccountField::Token => self.token = Zeroizing::new(text),
            AccountField::Proxy => self.proxy = text,
            AccountField::TrustedRoot => self.trusted_root = text,
            AccountField::BaseUrl => self.base_url = text,
            AccountField::Email => self.email = text,
            AccountField::Label => self.label = text,
        }
    }

    pub fn pick_deployment(&mut self, deployment: ProviderDeployment) {
        self.menu = None;
        self.tab = AccountTab::Token;
        if self.deployment != deployment {
            self.deployment = deployment;
            self.reset_origins();
        }
    }

    fn following_web(&mut self, change: impl FnOnce(&mut Self)) {
        let follows = self.api_origin == self.derived_api_origin();
        change(self);
        if follows {
            self.api_origin = self.derived_api_origin();
        }
    }

    fn derived_api_origin(&self) -> String {
        let web = self.web_origin.trim().trim_end_matches(URL_PATH_SEPARATOR);
        match self.kind.target() {
            IntegrationTarget::Provider(kind) if !web.is_empty() => {
                format!("{web}{}", rest_suffix(kind))
            }
            _ => String::new(),
        }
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
                token: self.token.trim().to_owned().into(),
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

    pub fn drop_secrets(&mut self) {
        self.clear_token();
        self.proxy = without_credentials(&self.proxy);
    }

    pub fn clear_token(&mut self) {
        self.token = Zeroizing::default();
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

pub fn sign_in_line(state: ProviderSignInState) -> Option<::texts::Text> {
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
