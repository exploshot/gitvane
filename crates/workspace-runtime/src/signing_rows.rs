use std::path::Path;

use git_engine::signing::{
    COMMIT_KEY, FALSE, FORMAT_KEY, KEY_KEY, OPENPGP, PROGRAM_KEY, SSH, SSH_PROGRAM_KEY, TAG_KEY,
    TRUE, X509,
};
use shared_errors::{Error, Result, SettingsEditRejection};
use shared_types::settings_schema::SettingOption;
use shared_types::{SigningFormat, SigningSettings, SourcedSigningValue};

use crate::settings_document::{SettingDisplay, SettingValue};

const FORMATS: [SettingOption; 3] = [
    SettingOption { value: OPENPGP, label: "OpenPGP" },
    SettingOption { value: SSH, label: "SSH" },
    SettingOption { value: X509, label: "X.509" },
];
const PATH_UNREADABLE: &str = "the repository path is not valid UTF-8";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigningKey {
    Format,
    Key,
    CommitSign,
    TagSign,
    GpgProgram,
    SshProgram,
}

impl SigningKey {
    pub const ALL: [Self; 6] = [
        Self::Format,
        Self::Key,
        Self::CommitSign,
        Self::TagSign,
        Self::GpgProgram,
        Self::SshProgram,
    ];

    pub const fn config_key(self) -> &'static str {
        match self {
            Self::Format => FORMAT_KEY,
            Self::Key => KEY_KEY,
            Self::CommitSign => COMMIT_KEY,
            Self::TagSign => TAG_KEY,
            Self::GpgProgram => PROGRAM_KEY,
            Self::SshProgram => SSH_PROGRAM_KEY,
        }
    }

    pub fn from_config_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|candidate| candidate.config_key() == key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningRow {
    pub key: SigningKey,
    pub display: SettingDisplay,
    pub effective: Option<SourcedSigningValue>,
}

fn format_name(format: SigningFormat) -> &'static str {
    match format {
        SigningFormat::Openpgp => OPENPGP,
        SigningFormat::Ssh => SSH,
        SigningFormat::X509 => X509,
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
        (
            SigningKey::Format,
            SettingDisplay::Choice {
                options: &FORMATS,
                current: format_name(global.format).to_owned(),
            },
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
    displays
        .into_iter()
        .map(|(key, display, effective)| SigningRow { key, display, effective: effective.cloned() })
        .collect()
}

pub fn load(repository: Option<&Path>) -> Result<Vec<SigningRow>> {
    let path = repository
        .map(|path| {
            path.to_str().ok_or_else(|| Error::Validation { reason: PATH_UNREADABLE.to_owned() })
        })
        .transpose()?;
    git_engine::get_signing_settings(path).map(|settings| signing_rows(&settings))
}

pub fn save(key: SigningKey, value: SettingValue) -> Result<()> {
    let config_key = key.config_key();
    let written = match value {
        SettingValue::Toggle(true) => TRUE.to_owned(),
        SettingValue::Toggle(false) => FALSE.to_owned(),
        SettingValue::Choice(text) | SettingValue::Text(text) => text,
        SettingValue::Number(_)
        | SettingValue::Bindings(_)
        | SettingValue::Ecosystems(_)
        | SettingValue::Derivations(_) => {
            return Err(Error::SettingsEdit {
                key: config_key,
                reason: SettingsEditRejection::ValueKindMismatch,
            });
        }
    };
    git_engine::set_global_signing_value(config_key, &written)
}
