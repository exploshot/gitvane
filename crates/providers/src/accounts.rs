use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use shared_errors::{AccountRegistryRejection as Rejection, Error, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountProfile, AccountRegistry, AccountToolKind,
    RemoteRepositoryKey,
};

use crate::contract::auth::ApiToken;

pub const ACCOUNT_PROFILES_ROOT_SUBDIR: &str = "accounts";
pub const ACCOUNT_REFERENCE_FILE_NAME: &str = "account.json";

const CLAUDE_CODE_TOOL_DIR: &str = "claude-code";
const CODEX_TOOL_DIR: &str = "codex";
const CLAUDE_CODE_TOOL_LABEL: &str = "claude_code";
const CODEX_TOOL_LABEL: &str = "codex";
const KEYCHAIN_HANDLE_PREFIX: &str = "keychain:";
const ACCOUNT_CREDENTIAL_KEYCHAIN_SERVICE: &str = "com.gitvane.account-registry.credential.v1";
const ACCOUNT_REGISTRY_PROVIDER_LABEL: &str = "account-registry";

#[derive(Debug)]
pub enum ResolvedAccountCredential {
    SubscriptionProfile { directory: PathBuf },
    ApiKey { token: ApiToken },
    Endpoint { base_url: String },
}

#[derive(Serialize)]
struct AccountReferenceRecord<'a> {
    id: &'a str,
    tool: AccountToolKind,
    label: &'a str,
}

fn tool_dir_name(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => CLAUDE_CODE_TOOL_DIR,
        AccountToolKind::Codex => CODEX_TOOL_DIR,
    }
}

fn tool_label(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => CLAUDE_CODE_TOOL_LABEL,
        AccountToolKind::Codex => CODEX_TOOL_LABEL,
    }
}

fn refuse(reason: Rejection) -> Error {
    Error::AccountRegistry { reason }
}

fn keychain_error(detail: &str) -> Error {
    Error::Provider {
        provider: ACCOUNT_REGISTRY_PROVIDER_LABEL.to_owned(),
        detail: detail.to_owned(),
    }
}

fn io_error(operation: &'static str, path: &Path, detail: impl std::fmt::Display) -> Error {
    Error::Provider {
        provider: ACCOUNT_REGISTRY_PROVIDER_LABEL.to_owned(),
        detail: format!("{operation} failed for {}: {detail}", path.display()),
    }
}

pub fn select_account<'registry>(
    registry: &'registry AccountRegistry,
    tool: AccountToolKind,
    repository: Option<&RemoteRepositoryKey>,
) -> Result<&'registry AccountProfile> {
    let resolved = registry.resolve(tool, repository).map_err(refuse)?;
    resolved
        .into_iter()
        .next()
        .ok_or_else(|| refuse(Rejection::NoEligibleAccount { tool: tool_label(tool) }))
}

fn ensure_single_child(root: &Path, candidate: &Path, account: &str) -> Result<()> {
    let escaped = || refuse(Rejection::ProfileDirectoryEscapesRoot { account: account.to_owned() });
    let relative = candidate.strip_prefix(root).map_err(|_| escaped())?;
    let mut components = relative.components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(escaped()),
    }
}

pub fn account_profile_directory(
    app_data_root: &Path,
    profile: &AccountProfile,
) -> Result<PathBuf> {
    let scoped_root =
        app_data_root.join(ACCOUNT_PROFILES_ROOT_SUBDIR).join(tool_dir_name(profile.tool));
    let candidate = scoped_root.join(profile.directory_name());
    ensure_single_child(&scoped_root, &candidate, profile.id.as_str())?;
    Ok(candidate)
}

pub fn materialize_account_profile_directory(
    app_data_root: &Path,
    profile: &AccountProfile,
) -> Result<PathBuf> {
    let directory = account_profile_directory(app_data_root, profile)?;
    fs::create_dir_all(&directory)
        .map_err(|error| io_error("create_dir_all", &directory, error))?;
    let record = AccountReferenceRecord {
        id: profile.id.as_str(),
        tool: profile.tool,
        label: &profile.label,
    };
    let payload = serde_json::to_vec_pretty(&record)
        .map_err(|error| io_error("serialize", &directory, error))?;
    let file_path = directory.join(ACCOUNT_REFERENCE_FILE_NAME);
    fs::write(&file_path, payload).map_err(|error| io_error("write", &file_path, error))?;
    Ok(directory)
}

fn load_keychain_api_key(handle: &str) -> Result<ApiToken> {
    let reference = handle
        .strip_prefix(KEYCHAIN_HANDLE_PREFIX)
        .ok_or_else(|| keychain_error("credential handle is not a keychain reference"))?;
    let entry = keyring::Entry::new(ACCOUNT_CREDENTIAL_KEYCHAIN_SERVICE, reference)
        .map_err(|_| keychain_error("OS credential store is unavailable"))?;
    let bytes = entry.get_secret().map_err(|error| match error {
        keyring::Error::NoEntry => keychain_error("account api key is not present in the keychain"),
        _ => keychain_error("OS credential store could not read the account api key"),
    })?;
    ApiToken::from_secret(bytes)
}

pub fn load_account_credential(
    profile: &AccountProfile,
    app_data_root: &Path,
) -> Result<ResolvedAccountCredential> {
    match &profile.credential {
        AccountCredentialReference::SubscriptionProfile => {
            let directory = account_profile_directory(app_data_root, profile)?;
            Ok(ResolvedAccountCredential::SubscriptionProfile { directory })
        }
        AccountCredentialReference::ApiKey { handle } => {
            Ok(ResolvedAccountCredential::ApiKey { token: load_keychain_api_key(handle)? })
        }
        AccountCredentialReference::Endpoint { url } => {
            Ok(ResolvedAccountCredential::Endpoint { base_url: url.clone() })
        }
    }
}

pub fn resolve_account_credential(
    registry: &AccountRegistry,
    tool: AccountToolKind,
    repository: Option<&RemoteRepositoryKey>,
    app_data_root: &Path,
) -> Result<(AccountProfile, ResolvedAccountCredential)> {
    let profile = select_account(registry, tool, repository)?.clone();
    let credential = load_account_credential(&profile, app_data_root)?;
    Ok((profile, credential))
}
