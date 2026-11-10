use providers::oauth::config::{OAuthClientConfig, api_origin, web_origin};
use shared_types::provider::{
    ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderScopeProfile,
    ProviderSignInState, ProviderSignInStatus, ProviderTokenKind,
};

use crate::copy;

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
}

impl AccountField {
    pub const ALL: [Self; 5] =
        [Self::ApiOrigin, Self::WebOrigin, Self::Token, Self::Proxy, Self::TrustedRoot];

    pub fn label(self) -> &'static str {
        match self {
            Self::ApiOrigin => copy::ACCOUNT_API_ORIGIN,
            Self::WebOrigin => copy::ACCOUNT_WEB_ORIGIN,
            Self::Token => copy::ACCOUNT_TOKEN,
            Self::Proxy => copy::ACCOUNT_PROXY,
            Self::TrustedRoot => copy::ACCOUNT_TRUSTED_ROOT,
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::ApiOrigin => copy::ACCOUNT_API_ORIGIN_PLACEHOLDER,
            Self::WebOrigin => copy::ACCOUNT_WEB_ORIGIN_PLACEHOLDER,
            Self::Token => copy::ACCOUNT_TOKEN_PLACEHOLDER,
            Self::Proxy => copy::ACCOUNT_PROXY_PLACEHOLDER,
            Self::TrustedRoot => copy::ACCOUNT_TRUSTED_ROOT_PLACEHOLDER,
        }
    }

    pub fn multiline(self) -> bool {
        self == Self::TrustedRoot
    }

    pub fn masked(self) -> bool {
        self == Self::Token
    }

    fn next(self) -> Self {
        match self {
            Self::ApiOrigin => Self::WebOrigin,
            Self::WebOrigin => Self::Token,
            Self::Token => Self::Proxy,
            Self::Proxy => Self::TrustedRoot,
            Self::TrustedRoot => Self::ApiOrigin,
        }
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
    kind: ProviderKind,
    deployment: ProviderDeployment,
    token_kind: ProviderTokenKind,
    scope: ProviderScopeProfile,
    focus: Option<AccountField>,
    api_origin: String,
    web_origin: String,
    token: String,
    proxy: String,
    trusted_root: String,
}

impl Default for AccountForm {
    fn default() -> Self {
        Self {
            visibility: Visibility::Auto,
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            token_kind: ProviderTokenKind::PersonalAccess,
            scope: ProviderScopeProfile::Full,
            focus: None,
            api_origin: api_origin(ProviderKind::GitHub).to_owned(),
            web_origin: web_origin(ProviderKind::GitHub).to_owned(),
            token: String::new(),
            proxy: String::new(),
            trusted_root: String::new(),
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
        self.focus = None;
    }

    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            ProviderKind::GitHub => copy::ACCOUNT_GITHUB,
            ProviderKind::GitLab => copy::ACCOUNT_GITLAB,
        }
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
        self.focus
    }

    pub fn focus(&mut self, field: Option<AccountField>) {
        self.focus = field;
    }

    pub fn focus_next(&mut self) {
        self.focus = self.focus.map(AccountField::next);
    }

    pub fn text(&self, field: AccountField) -> &str {
        match field {
            AccountField::ApiOrigin => &self.api_origin,
            AccountField::WebOrigin => &self.web_origin,
            AccountField::Token => &self.token,
            AccountField::Proxy => &self.proxy,
            AccountField::TrustedRoot => &self.trusted_root,
        }
    }

    pub fn set_text(&mut self, field: AccountField, text: String) {
        match field {
            AccountField::ApiOrigin => self.api_origin = text,
            AccountField::WebOrigin => self.web_origin = text,
            AccountField::Token => self.token = text,
            AccountField::Proxy => self.proxy = text,
            AccountField::TrustedRoot => self.trusted_root = text,
        }
    }

    pub fn cycle_kind(&mut self) {
        self.kind = match self.kind {
            ProviderKind::GitHub => ProviderKind::GitLab,
            ProviderKind::GitLab => ProviderKind::GitHub,
        };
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
        let (api, web) = match self.deployment {
            ProviderDeployment::Cloud => (api_origin(self.kind), web_origin(self.kind)),
            ProviderDeployment::SelfHosted => ("", ""),
        };
        self.api_origin = api.to_owned();
        self.web_origin = web.to_owned();
    }

    pub fn missing(&self) -> Option<AccountField> {
        [AccountField::ApiOrigin, AccountField::WebOrigin, AccountField::Token]
            .into_iter()
            .find(|field| self.text(*field).trim().is_empty())
    }

    pub fn request(&self) -> Result<ProviderConnectRequest, AccountField> {
        if let Some(field) = self.missing() {
            return Err(field);
        }
        let optional = |text: &str| {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        };
        Ok(ProviderConnectRequest {
            kind: self.kind,
            deployment: self.deployment,
            api_origin: self.api_origin.trim().to_owned(),
            web_origin: self.web_origin.trim().to_owned(),
            token: self.token.trim().to_owned(),
            token_kind: self.token_kind,
            proxy: optional(&self.proxy),
            trusted_root_pem: optional(&self.trusted_root),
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
