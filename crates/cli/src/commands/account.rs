use clap::Subcommand;
use shared_errors::Error;
use shared_types::provider::{
    ProviderConnectRequest, ProviderDeployment, ProviderKind, ProviderTokenKind,
};

use crate::data_dir;
use crate::reply::{Failure, Output};

const TOKEN_ENV_MISSING: &str = "provider token environment variable is unavailable";
const TRUSTED_ROOT_OPERATION: &str = "read_provider_trusted_root";
const TRUSTED_ROOT_TOO_LARGE: &str = "provider trusted root exceeds its size limit";
const TRUSTED_ROOT_NOT_UTF8: &str = "provider trusted root must be UTF-8";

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
    #[value(name = "github")]
    GitHub,
    #[value(name = "gitlab")]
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
        #[arg(long)]
        kind: KindArg,
        #[arg(long, default_value = "cloud")]
        deployment: DeploymentArg,
        #[arg(long, value_parser = crate::parse_text)]
        api_origin: String,
        #[arg(long, value_parser = crate::parse_text)]
        web_origin: String,
        #[arg(long, value_parser = crate::parse_text)]
        token_env: String,
        #[arg(long, value_parser = crate::parse_text)]
        proxy: Option<String>,
        #[arg(long, value_parser = crate::parse_path)]
        trusted_root_pem_file: Option<std::path::PathBuf>,
    },
    #[command(about = "Disconnect a saved provider account")]
    Disconnect {
        #[arg(long, value_parser = crate::parse_text)]
        connection_id: String,
    },
    #[command(about = "Map a provider repository for a connected account")]
    Map {
        #[arg(long, value_parser = crate::parse_text)]
        connection_id: String,
        #[arg(long, value_parser = crate::parse_text)]
        full_path: String,
        #[arg(long, value_parser = crate::parse_text)]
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
        ProviderAccountCommand::List => {
            let store = provider_store()?;
            let listing = gitvane_core::provider_accounts::list(&store)?;
            let text = listing
                .accounts
                .iter()
                .map(|entry| {
                    format!(
                        "{}  {}  {}  saved profile\n",
                        entry.account.connection_id, entry.account.kind, entry.account.login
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
            let store = provider_store()?;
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
            let account = gitvane_core::provider_accounts::connect(&store, request).await?;
            Output::new(
                "account.provider.connect",
                &account,
                format!("Connected {} as {}\n", account.kind, account.login),
            )
        }
        ProviderAccountCommand::Disconnect { connection_id } => {
            let store = provider_store()?;
            store.delete_conditional_validators_for_scope(connection_id.clone()).await?;
            gitvane_core::provider_accounts::disconnect_profile(
                &store,
                &connection_id,
                &providers::contract::auth::OsApiCredentialStore,
                &providers::oauth::secret::OsOAuthCredentialStore,
            )?;
            Output::new(
                "account.provider.disconnect",
                &connection_id,
                "Provider account disconnected\n".to_owned(),
            )
        }
        ProviderAccountCommand::Map { connection_id, full_path, token_env } => {
            let store = provider_store()?;
            let supplied = token_env
                .map(|name| token(&name, &connection_id))
                .transpose()?
                .map(|secret| providers::contract::auth::ApiToken::from_secret(secret.into_bytes()))
                .transpose()?;
            let session =
                gitvane_core::provider_accounts::Session::open(&store, &connection_id, supplied)
                    .await?;
            let mapped = session.map(&full_path).await?;
            Output::new(
                "account.provider.map",
                &mapped,
                format!("{}  {}\n", mapped.full_path, mapped.web_url),
            )
        }
    }
}
