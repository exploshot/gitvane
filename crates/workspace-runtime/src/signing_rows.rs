use std::path::Path;

use engine_git::signing::{
    COMMIT_KEY, FALSE, FORMAT_KEY, KEY_KEY, PROGRAM_KEY, SSH_PROGRAM_KEY, TAG_KEY, TRUE,
    USER_EMAIL_KEY, USER_NAME_KEY,
};
use shared_errors::{Error, Result, SettingsEditRejection};
use shared_types::settings_id::SettingChoice;
use shared_types::settings_schema::SettingScope;
use shared_types::{
    CommitIdentity, IdentityValues, SigningFormat, SigningSettings, SourcedSigningValue,
};
use store::SqlStore;

use crate::settings_document::{SettingDisplay, SettingValue};

const FORMATS: [SettingChoice; 3] =
    [SettingChoice::OpenPgp, SettingChoice::Ssh, SettingChoice::X509];
const NOREPLY_HOSTS: [(&str, char, &str); 2] = [
    ("github.com", '+', "users.noreply.github.com"),
    ("gitlab.com", '-', "users.noreply.gitlab.com"),
];
const PATH_UNREADABLE: &str = "the repository path is not valid UTF-8";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigningKey {
    UserName,
    UserEmail,
    Format,
    Key,
    CommitSign,
    TagSign,
    GpgProgram,
    SshProgram,
}

impl SigningKey {
    pub const ALL: [Self; 8] = [
        Self::UserName,
        Self::UserEmail,
        Self::Format,
        Self::Key,
        Self::CommitSign,
        Self::TagSign,
        Self::GpgProgram,
        Self::SshProgram,
    ];

    pub const fn config_key(self) -> &'static str {
        match self {
            Self::UserName => USER_NAME_KEY,
            Self::UserEmail => USER_EMAIL_KEY,
            Self::Format => FORMAT_KEY,
            Self::Key => KEY_KEY,
            Self::CommitSign => COMMIT_KEY,
            Self::TagSign => TAG_KEY,
            Self::GpgProgram => PROGRAM_KEY,
            Self::SshProgram => SSH_PROGRAM_KEY,
        }
    }

    pub const fn is_identity(self) -> bool {
        matches!(self, Self::UserName | Self::UserEmail)
    }

    pub fn from_config_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|candidate| candidate.config_key() == key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningRow {
    pub key: SigningKey,
    pub scope: SettingScope,
    pub display: SettingDisplay,
    pub effective: Option<SourcedSigningValue>,
}

fn format_choice(format: SigningFormat) -> SettingChoice {
    match format {
        SigningFormat::Openpgp => SettingChoice::OpenPgp,
        SigningFormat::Ssh => SettingChoice::Ssh,
        SigningFormat::X509 => SettingChoice::X509,
    }
}

fn text(value: &Option<String>) -> SettingDisplay {
    match value {
        Some(value) => SettingDisplay::Text(value.clone()),
        None => SettingDisplay::UnsetText,
    }
}

pub fn signing_rows(settings: &SigningSettings) -> Vec<SigningRow> {
    let (global, effective) = (&settings.global, settings.effective.as_ref());
    let displays = [
        (SigningKey::UserName, text(&global.identity.name), effective.map(|values| &values.name)),
        (
            SigningKey::UserEmail,
            text(&global.identity.email),
            effective.map(|values| &values.email),
        ),
        (
            SigningKey::Format,
            SettingDisplay::Choice { options: &FORMATS, current: format_choice(global.format) },
            effective.map(|values| &values.format),
        ),
        (SigningKey::Key, text(&global.key), effective.map(|values| &values.key)),
        (
            SigningKey::CommitSign,
            SettingDisplay::Toggle(global.commit_sign),
            effective.map(|values| &values.commit_sign),
        ),
        (
            SigningKey::TagSign,
            SettingDisplay::Toggle(global.tag_sign),
            effective.map(|values| &values.tag_sign),
        ),
        (
            SigningKey::GpgProgram,
            text(&global.gpg_program),
            effective.map(|values| &values.gpg_program),
        ),
        (
            SigningKey::SshProgram,
            text(&global.ssh_program),
            effective.map(|values| &values.ssh_program),
        ),
    ];
    let own = settings.local.iter().flat_map(|local| {
        [
            (SigningKey::UserName, text(&local.name), effective.map(|values| &values.name)),
            (SigningKey::UserEmail, text(&local.email), effective.map(|values| &values.email)),
        ]
    });
    let row = |scope| {
        move |(key, display, effective): (_, _, Option<&SourcedSigningValue>)| SigningRow {
            key,
            scope,
            display,
            effective: effective.cloned(),
        }
    };
    displays
        .into_iter()
        .map(row(SettingScope::Global))
        .chain(own.map(row(SettingScope::Repository)))
        .collect()
}

pub fn load(repository: Option<&Path>) -> Result<Vec<SigningRow>> {
    let path = repository.map(readable).transpose()?;
    engine_git::get_signing_settings(path, engine_git::GitEnvironmentPolicy::ScrubInherited)
        .map(|settings| signing_rows(&settings))
}

fn readable(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| Error::Validation { reason: PATH_UNREADABLE.to_owned() })
}

pub fn current_identity(repository: Option<&Path>) -> Result<(IdentityValues, IdentityValues)> {
    let path = repository.map(readable).transpose()?;
    let settings =
        engine_git::get_signing_settings(path, engine_git::GitEnvironmentPolicy::ScrubInherited)?;
    let everywhere = settings.global.identity;
    let effective = match settings.effective {
        Some(effective) => {
            IdentityValues { name: effective.name.value, email: effective.email.value }
        }
        None => everywhere.clone(),
    };
    Ok((everywhere, effective))
}

pub fn write_commit_identity(identity: CommitIdentity, repository: Option<&Path>) -> Result<()> {
    let path = repository.map(readable).transpose()?;
    for (key, value) in [(USER_NAME_KEY, &identity.name), (USER_EMAIL_KEY, &identity.email)] {
        engine_git::check_identity_value(path, key, value)?;
    }
    write_commit_setting(SigningKey::UserName, SettingValue::Text(identity.name), repository)?;
    write_commit_setting(SigningKey::UserEmail, SettingValue::Text(identity.email), repository)
}

pub async fn noreply_addresses(store: &SqlStore) -> Result<Vec<String>> {
    let mut addresses = Vec::new();
    for account in store.list_provider_accounts().await? {
        let Some(login) = account.login else { continue };
        let id = account.remote_account_id;
        if !id.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let known = NOREPLY_HOSTS.iter().find(|(host, ..)| *host == account.host.as_str());
        if let Some((_, separator, domain)) = known {
            addresses.push(format!("{id}{separator}{login}@{domain}"));
        }
    }
    addresses.sort();
    addresses.dedup();
    Ok(addresses)
}

pub fn write_commit_setting(
    key: SigningKey,
    value: SettingValue,
    repository: Option<&Path>,
) -> Result<()> {
    let config_key = key.config_key();
    let written = match value {
        SettingValue::Toggle(true) => TRUE.to_owned(),
        SettingValue::Toggle(false) => FALSE.to_owned(),
        SettingValue::Choice(choice) => choice.value().to_owned(),
        SettingValue::Text(text) => text,
        SettingValue::Number(_)
        | SettingValue::Bindings(_)
        | SettingValue::SyntaxColors(_)
        | SettingValue::Ecosystems(_)
        | SettingValue::Derivations(_) => {
            return Err(Error::SettingsEdit {
                key: config_key,
                reason: SettingsEditRejection::ValueKindMismatch,
            });
        }
    };
    match repository {
        Some(path) if key.is_identity() => {
            engine_git::set_repository_identity_value(readable(path)?, config_key, &written)
        }
        _ => engine_git::set_global_signing_value(config_key, &written),
    }
}
