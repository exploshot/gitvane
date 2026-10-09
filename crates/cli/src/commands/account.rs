use std::sync::Arc;

use clap::Subcommand;
use shared_errors::Error;
use shared_types::provider::{
    ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderScopeProfile,
    ProviderSignInRequest, ProviderSignInStatus, ProviderTokenKind,
};

use crate::data_dir;
use crate::reply::{Failure, Output};

fn compatibility_text(
    compatibility: Option<&shared_types::provider::ProviderCompatibility>,
) -> String {
    match compatibility {
        Some(compatibility) => {
            format!("{COMPATIBILITY_PREFIX}{}", crate::views::provider_compatibility(compatibility))
        }
        None => String::new(),
    }
}

pub fn provider_map_output(
    mapped: &shared_types::MappedProviderRepository,
) -> Result<Output, Failure> {
    let hint = match &mapped.stale_remote_url {
        Some(stale) => crate::views::pr_stale_remote_url(stale),
        None => String::new(),
    };
    Output::new(
        "account.provider.map",
        mapped,
        format!("{}  {}\n{hint}", mapped.repository.full_path, mapped.repository.web_url),
    )
}

const TOKEN_ENV_MISSING: &str = "provider token environment variable is unavailable";
const TRUSTED_ROOT_OPERATION: &str = "read_provider_trusted_root";
const TRUSTED_ROOT_TOO_LARGE: &str = "provider trusted root exceeds its size limit";
const TRUSTED_ROOT_NOT_UTF8: &str = "provider trusted root must be UTF-8";
const VERIFY_OPENED: &str = "Verification page opened\n";
const COMPATIBILITY_PREFIX: &str = "  compatibility: ";
const CALLBACK_DELIVERED: &str = "Provider callback delivered\n";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AccountCommand {
    #[command(about = "Manage provider accounts")]
    Provider {
        #[command(subcommand)]
        command: ProviderAccountCommand,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum KindArg {
    #[value(name = "github", alias = "git-hub")]
    GitHub,
    #[value(name = "gitlab", alias = "git-lab")]
    GitLab,
}

impl From<KindArg> for ProviderKind {
    fn from(value: KindArg) -> Self {
        match value {
            KindArg::GitHub => Self::GitHub,
            KindArg::GitLab => Self::GitLab,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum DeploymentArg {
    Cloud,
    SelfHosted,
}

impl From<DeploymentArg> for ProviderDeployment {
    fn from(value: DeploymentArg) -> Self {
        match value {
            DeploymentArg::Cloud => Self::Cloud,
            DeploymentArg::SelfHosted => Self::SelfHosted,
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ProviderAccountCommand {
    #[command(about = "List saved provider accounts")]
    List,
    #[command(about = "Connect a provider account using a token environment variable")]
    Connect {
        #[arg(long, help = "Provider kind to connect")]
        kind: KindArg,
        #[arg(long, default_value = "cloud", help = "Provider deployment kind")]
        deployment: DeploymentArg,
        #[arg(long, value_parser = crate::parse_text, help = "Provider API origin URL")]
        api_origin: String,
        #[arg(long, value_parser = crate::parse_text, help = "Provider web origin URL")]
        web_origin: String,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the provider token")]
        token_env: String,
        #[arg(long, value_parser = crate::parse_text, help = "Proxy URL for provider requests")]
        proxy: Option<String>,
        #[arg(long, value_parser = crate::parse_path, help = "PEM file containing a trusted provider root")]
        trusted_root_pem_file: Option<std::path::PathBuf>,
    },
    #[command(about = "Disconnect a saved provider account")]
    Disconnect {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
    },
    #[command(about = "Map a provider repository for a connected account")]
    Map {
        #[arg(long, value_parser = crate::parse_text, help = "Provider connection to use")]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Full provider repository path")]
        full_path: String,
        #[arg(long, value_parser = crate::parse_text, help = "GitLab numeric project id for a renamed path")]
        remote_id: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Environment variable containing the provider token")]
        token_env: Option<String>,
    },
    #[command(about = "Inspect provider OAuth configuration")]
    Oauth {
        #[command(subcommand)]
        command: OAuthCommand,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum OAuthCommand {
    #[command(about = "Show provider OAuth availability and verification setup")]
    Availability,
    #[command(about = "Begin provider sign-in")]
    Begin {
        #[arg(
            value_enum,
            required_unless_present = "kind_option",
            conflicts_with = "kind_option",
            help = "Provider kind to connect"
        )]
        kind: Option<KindArg>,
        #[arg(
            long = "kind",
            value_enum,
            required_unless_present = "kind",
            help = "Provider kind to connect"
        )]
        kind_option: Option<KindArg>,
        #[arg(long, default_value = "full", help = "Permissions requested from the provider")]
        scope: ScopeArg,
    },
    #[command(about = "Reopen the verification page for a provider sign-in")]
    Verify {
        #[arg(value_parser = crate::parse_text, help = "OAuth attempt to verify")]
        attempt_id: String,
    },
    #[command(about = "Deliver a provider browser callback from standard input")]
    Callback,
    #[command(about = "Show the state of a provider sign-in")]
    Poll {
        #[arg(long, value_parser = crate::parse_text, help = "OAuth attempt to inspect or cancel")]
        attempt_id: String,
    },
    #[command(about = "Cancel a provider sign-in")]
    Cancel {
        #[arg(long, value_parser = crate::parse_text, help = "OAuth attempt to inspect or cancel")]
        attempt_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ScopeArg {
    Full,
    ReadOnly,
}

impl From<ScopeArg> for ProviderScopeProfile {
    fn from(value: ScopeArg) -> Self {
        match value {
            ScopeArg::Full => Self::Full,
            ScopeArg::ReadOnly => Self::ReadOnly,
        }
    }
}

fn sign_in_text(status: &ProviderSignInStatus) -> String {
    let mut text = format!("{}  {:?}  {:?}\n", status.attempt_id, status.kind, status.state);
    if let (Some(url), Some(code)) = (&status.verification_url, &status.user_code) {
        text.push_str(&format!("Open {url} and enter code {code}\n"));
    }
    if let Some(account) = &status.account {
        text.push_str(&format!("Connected {} as {}\n", account.kind, account.login));
    }
    if let Some(failure) = &status.failure {
        text.push_str(&format!("{}\n", failure.message));
    }
    text
}

pub(crate) fn token(name: &str, host: &str) -> Result<String, Error> {
    std::env::var(name).map_err(|_| Error::MissingCredential {
        host: host.to_owned(),
        username: Some(TOKEN_ENV_MISSING.to_owned()),
    })
}

fn provider_store() -> Result<store::SqlStore, Failure> {
    Ok(store::open_peer_sql_store(&data_dir::app_data_dir()?)?)
}

fn provider_service() -> Result<gitvane_core::provider_service::ProviderService, Failure> {
    let store = Arc::new(provider_store()?);
    Ok(gitvane_core::provider_service::ProviderService::new(Arc::clone(&store), store)?)
}

fn trusted_root(path: std::path::PathBuf) -> Result<String, Error> {
    use std::io::Read;

    let file = std::fs::File::open(&path).map_err(|error| Error::Repo {
        operation: TRUSTED_ROOT_OPERATION,
        path: Some(path.clone()),
        detail: error.to_string(),
    })?;
    let mut bytes = Vec::new();
    file.take((providers::transport::MAX_CERTIFICATE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::Repo {
            operation: TRUSTED_ROOT_OPERATION,
            path: Some(path),
            detail: error.to_string(),
        })?;
    if bytes.len() > providers::transport::MAX_CERTIFICATE_BYTES {
        return Err(Error::Validation { reason: TRUSTED_ROOT_TOO_LARGE.to_owned() });
    }
    String::from_utf8(bytes)
        .map_err(|_| Error::Validation { reason: TRUSTED_ROOT_NOT_UTF8.to_owned() })
}

pub async fn run(command: AccountCommand) -> Result<Output, Failure> {
    let AccountCommand::Provider { command } = command;
    match command {
        ProviderAccountCommand::Oauth { command: OAuthCommand::Availability } => {
            let availability = gitvane_core::oauth::get_provider_oauth_availability_impl();
            let text = availability
                .providers
                .iter()
                .map(|provider| {
                    if provider.configured {
                        format!("{}  available  {}\n", provider.kind, provider.client_id_variable)
                    } else {
                        format!(
                            "{}  unavailable  configure {}\n",
                            provider.kind, provider.client_id_variable
                        )
                    }
                })
                .collect::<Vec<_>>()
                .join("");
            Output::new("account.provider.oauth.availability", &availability, text)
        }
        ProviderAccountCommand::Oauth {
            command: OAuthCommand::Begin { kind, kind_option, scope },
        } => {
            let kind = kind.or(kind_option).ok_or_else(|| Error::Validation {
                reason: "provider kind is required".to_owned(),
            })?;
            let status = crate::oauth_session::begin(ProviderSignInRequest {
                kind: kind.into(),
                scope_profile: scope.into(),
            })
            .await?;
            Output::new("account.provider.oauth.begin", &status, sign_in_text(&status))
        }
        ProviderAccountCommand::Oauth { command: OAuthCommand::Verify { attempt_id } } => {
            crate::oauth_session::verify(attempt_id.clone()).await?;
            Output::new("account.provider.oauth.verify", &attempt_id, VERIFY_OPENED.to_owned())
        }
        ProviderAccountCommand::Oauth { command: OAuthCommand::Callback } => {
            crate::oauth_session::callback().await?;
            Output::new("account.provider.oauth.callback", &(), CALLBACK_DELIVERED.to_owned())
        }
        ProviderAccountCommand::Oauth { command: OAuthCommand::Poll { attempt_id } } => {
            let status = crate::oauth_session::poll(attempt_id).await?;
            Output::new("account.provider.oauth.poll", &status, sign_in_text(&status))
        }
        ProviderAccountCommand::Oauth { command: OAuthCommand::Cancel { attempt_id } } => {
            let status = crate::oauth_session::cancel(attempt_id).await?;
            Output::new("account.provider.oauth.cancel", &status, sign_in_text(&status))
        }
        ProviderAccountCommand::List => {
            let store = provider_store()?;
            let listing = gitvane_core::provider_accounts::list(&store)?;
            let text = listing
                .accounts
                .iter()
                .map(|entry| {
                    format!(
                        "{}  {}  {}  saved profile\n{}",
                        entry.account.connection_id,
                        entry.account.kind,
                        entry.account.login,
                        compatibility_text(entry.compatibility.as_ref()),
                    )
                })
                .chain(listing.unavailable.iter().map(|entry| {
                    format!("{}  unavailable: {}\n", entry.connection_id, entry.detail)
                }))
                .collect::<Vec<_>>()
                .join("");
            Output::new("account.provider.list", &listing, text)
        }
        ProviderAccountCommand::Connect {
            kind,
            deployment,
            api_origin,
            web_origin,
            token_env,
            proxy,
            trusted_root_pem_file,
        } => {
            let secret = token(&token_env, &api_origin)?;
            let trusted_root_pem = trusted_root_pem_file.map(trusted_root).transpose()?;
            let request = ProviderConnectRequest {
                kind: kind.into(),
                deployment: deployment.into(),
                api_origin,
                web_origin,
                token: secret,
                token_kind: ProviderTokenKind::PersonalAccess,
                proxy,
                trusted_root_pem,
            };
            let service = provider_service()?;
            let transport = gitvane_core::provider_accounts::connect_transport(&request)?;
            let account = service.connect_with_transport(request, transport).await?;
            Output::new(
                "account.provider.connect",
                &account,
                format!(
                    "Connected {} as {}\n{}",
                    account.kind,
                    account.login,
                    compatibility_text(account.compatibility.as_ref())
                ),
            )
        }
        ProviderAccountCommand::Disconnect { connection_id } => {
            provider_service()?.disconnect(&connection_id).await?;
            Output::new(
                "account.provider.disconnect",
                &connection_id,
                "Provider account disconnected\n".to_owned(),
            )
        }
        ProviderAccountCommand::Map { connection_id, full_path, remote_id, token_env } => {
            let store = Arc::new(provider_store()?);
            let supplied = token_env
                .map(|name| token(&name, &connection_id))
                .transpose()?
                .map(|secret| providers::contract::auth::ApiToken::from_secret(secret.into_bytes()))
                .transpose()?;
            let session =
                gitvane_core::provider_accounts::Session::open(store, &connection_id, supplied)
                    .await?;
            provider_map_output(
                &session.map_linked_with_remote_id(&full_path, remote_id.as_deref()).await?,
            )
        }
    }
}
