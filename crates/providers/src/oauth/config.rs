use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderOAuthAvailability, ProviderOAuthGrant, ProviderOAuthProviderAvailability,
    ProviderScopeProfile,
};

use crate::contract::identity::ProviderKind;

pub const GITHUB_CLIENT_ID_VARIABLE: &str = "GITVANE_GITHUB_CLIENT_ID";
pub const GITLAB_CLIENT_ID_VARIABLE: &str = "GITVANE_GITLAB_CLIENT_ID";

// Registered GitVane GitHub OAuth App client ID, see NGG-200.
pub const GITHUB_REGISTERED_CLIENT_ID: &str = "Ov23li2yX3NP5zLS3onW";

pub const GITHUB_DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
pub const GITHUB_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
pub const GITHUB_VERIFICATION_URL: &str = "https://github.com/login/device";
pub const GITHUB_DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

pub const GITLAB_AUTHORIZE_URL: &str = "https://gitlab.com/oauth/authorize";
pub const GITLAB_TOKEN_URL: &str = "https://gitlab.com/oauth/token";
pub const GITLAB_REDIRECT_URI: &str = "dev.gitvane.app://oauth/gitlab";
pub const GITLAB_CALLBACK_SCHEME: &str = "dev.gitvane.app";
pub const GITLAB_CALLBACK_HOST: &str = "oauth";
pub const GITLAB_CALLBACK_PATH: &str = "/gitlab";

pub const GITHUB_SCOPES: [&str; 2] = ["repo", "read:user"];
pub const GITLAB_SCOPES: [&str; 1] = ["api"];
pub const GITLAB_READ_ONLY_SCOPES: [&str; 1] = ["read_api"];

pub const MAX_CLIENT_ID_BYTES: usize = 255;

const INVALID_CLIENT_ID: &str = "provider OAuth client identifier is invalid";
const NOT_CONFIGURED_GITHUB: &str = "GitHub sign-in is not configured for this build";
const NOT_CONFIGURED_GITLAB: &str = "GitLab sign-in is not configured for this build";

const BUILD_GITHUB_CLIENT_ID: Option<&str> = option_env!("GITVANE_GITHUB_CLIENT_ID");
const BUILD_GITLAB_CLIENT_ID: Option<&str> = option_env!("GITVANE_GITLAB_CLIENT_ID");

pub struct OAuthClientConfig {
    kind: ProviderKind,
    client_id: String,
}

impl OAuthClientConfig {
    pub fn resolve(kind: ProviderKind) -> Result<Self> {
        resolve_client_id(kind, std::env::var(client_id_variable(kind)), build_client_id(kind))
    }

    pub fn new(kind: ProviderKind, client_id: &str) -> Result<Self> {
        let client_id = client_id.trim();
        let acceptable = !client_id.is_empty()
            && client_id.len() <= MAX_CLIENT_ID_BYTES
            && client_id.chars().all(|character| character.is_ascii_graphic());
        if !acceptable {
            return Err(Error::Validation { reason: INVALID_CLIENT_ID.to_owned() });
        }
        Ok(Self { kind, client_id: client_id.to_owned() })
    }

    pub fn kind(&self) -> ProviderKind {
        self.kind
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn grant(&self) -> ProviderOAuthGrant {
        match self.kind {
            ProviderKind::GitHub => ProviderOAuthGrant::DeviceCode,
            ProviderKind::GitLab => ProviderOAuthGrant::AuthorizationCodePkce,
        }
    }

    pub fn scopes(&self, profile: ProviderScopeProfile) -> Vec<String> {
        scopes_for(self.kind, profile)
    }
}

pub fn scopes_for(kind: ProviderKind, profile: ProviderScopeProfile) -> Vec<String> {
    let scopes: &[&str] = match (kind, profile) {
        (ProviderKind::GitHub, _) => &GITHUB_SCOPES,
        (ProviderKind::GitLab, ProviderScopeProfile::Full) => &GITLAB_SCOPES,
        (ProviderKind::GitLab, ProviderScopeProfile::ReadOnly) => &GITLAB_READ_ONLY_SCOPES,
    };
    scopes.iter().map(|scope| (*scope).to_owned()).collect()
}

pub fn client_id_variable(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::GitHub => GITHUB_CLIENT_ID_VARIABLE,
        ProviderKind::GitLab => GITLAB_CLIENT_ID_VARIABLE,
    }
}

pub fn not_configured_detail(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::GitHub => NOT_CONFIGURED_GITHUB,
        ProviderKind::GitLab => NOT_CONFIGURED_GITLAB,
    }
}

pub fn availability() -> ProviderOAuthAvailability {
    ProviderOAuthAvailability {
        providers: [ProviderKind::GitHub, ProviderKind::GitLab]
            .into_iter()
            .map(|kind| {
                let configured = OAuthClientConfig::resolve(kind);
                let (configured, configuration_error) = match configured {
                    Ok(_) => (true, None),
                    Err(Error::Provider { detail, .. }) => (false, Some(detail)),
                    Err(_) => (false, Some(INVALID_CLIENT_ID.to_owned())),
                };
                ProviderOAuthProviderAvailability {
                    kind: wire_kind(kind),
                    configured,
                    configuration_error,
                    client_id_variable: client_id_variable(kind).to_owned(),
                    scopes: scopes_for(kind, ProviderScopeProfile::Full),
                    read_only_scopes: scopes_for(kind, ProviderScopeProfile::ReadOnly),
                    grant: match kind {
                        ProviderKind::GitHub => ProviderOAuthGrant::DeviceCode,
                        ProviderKind::GitLab => ProviderOAuthGrant::AuthorizationCodePkce,
                    },
                }
            })
            .collect(),
    }
}

pub fn wire_kind(kind: ProviderKind) -> shared_types::provider::ProviderKind {
    match kind {
        ProviderKind::GitHub => shared_types::provider::ProviderKind::GitHub,
        ProviderKind::GitLab => shared_types::provider::ProviderKind::GitLab,
    }
}

pub fn domain_kind(kind: shared_types::provider::ProviderKind) -> ProviderKind {
    match kind {
        shared_types::provider::ProviderKind::GitHub => ProviderKind::GitHub,
        shared_types::provider::ProviderKind::GitLab => ProviderKind::GitLab,
    }
}

pub fn api_origin(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::GitHub => "https://api.github.com",
        ProviderKind::GitLab => "https://gitlab.com/api/v4",
    }
}

pub fn web_origin(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::GitHub => "https://github.com",
        ProviderKind::GitLab => "https://gitlab.com",
    }
}

pub fn resolve_client_id(
    kind: ProviderKind,
    runtime: std::result::Result<String, std::env::VarError>,
    build: Option<&str>,
) -> Result<OAuthClientConfig> {
    let runtime_value = match runtime {
        Ok(value) if !value.trim().is_empty() => Some(value),
        Ok(_) => return Err(Error::Validation { reason: INVALID_CLIENT_ID.to_owned() }),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(Error::Validation { reason: INVALID_CLIENT_ID.to_owned() })
        }
    };
    if let Some(raw) = runtime_value {
        return OAuthClientConfig::new(kind, &raw);
    }
    if let Some(raw) = non_blank(build) {
        return OAuthClientConfig::new(kind, raw);
    }
    match default_client_id(kind) {
        Some(default) => OAuthClientConfig::new(kind, default),
        None => Err(Error::Provider {
            provider: kind.label().to_owned(),
            detail: not_configured_detail(kind).to_owned(),
        }),
    }
}

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.filter(|raw| !raw.trim().is_empty())
}

fn build_client_id(kind: ProviderKind) -> Option<&'static str> {
    match kind {
        ProviderKind::GitHub => BUILD_GITHUB_CLIENT_ID,
        ProviderKind::GitLab => BUILD_GITLAB_CLIENT_ID,
    }
}

fn default_client_id(kind: ProviderKind) -> Option<&'static str> {
    match kind {
        ProviderKind::GitHub => Some(GITHUB_REGISTERED_CLIENT_ID),
        ProviderKind::GitLab => None,
    }
}
