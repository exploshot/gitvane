use git2::{Config, ConfigEntry, ConfigLevel, ErrorCode};
use shared_errors::{Error, SettingsEditRejection};
use shared_types::{
    EffectiveSigningValues, IdentityValues, SigningFormat, SigningSettings, SigningValues,
    SourcedSigningValue,
};

use crate::GitEnvironmentPolicy;
use crate::repository::git_err;

const OPERATION: &str = "signing_configuration";
pub const USER_NAME_KEY: &str = "user.name";
pub const USER_EMAIL_KEY: &str = "user.email";
pub const FORMAT_KEY: &str = "gpg.format";
pub const KEY_KEY: &str = "user.signingkey";
pub const COMMIT_KEY: &str = "commit.gpgsign";
pub const TAG_KEY: &str = "tag.gpgsign";
pub const FORCE_TAG_KEY: &str = "tag.forcesignannotated";
pub const PROGRAM_KEY: &str = "gpg.program";
pub const SSH_PROGRAM_KEY: &str = "gpg.ssh.program";
pub const OPENPGP_PROGRAM_KEY: &str = "gpg.openpgp.program";
pub const X509_PROGRAM_KEY: &str = "gpg.x509.program";
pub const SSH_DEFAULT_KEY_COMMAND: &str = "gpg.ssh.defaultKeyCommand";
pub const OPENPGP: &str = "openpgp";
pub const SSH: &str = "ssh";
pub const X509: &str = "x509";
pub const TRUE: &str = "true";
pub const FALSE: &str = "false";
pub const LOCAL_LEVEL: &str = "local";
pub const GLOBAL_LEVEL: &str = "global";
pub const SYSTEM_LEVEL: &str = "system";
pub const APPLICATION_LEVEL: &str = "application";

fn invalid(detail: &str) -> Error {
    Error::Signing { detail: detail.to_owned() }
}

fn optional(config: &Config, key: &str) -> Result<Option<String>, Error> {
    match config.get_string(key) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn enabled(config: &Config, key: &str) -> Result<bool, Error> {
    match config.get_bool(key) {
        Ok(value) => Ok(value),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn format(config: &Config) -> Result<SigningFormat, Error> {
    match optional(config, FORMAT_KEY)?.as_deref() {
        None | Some(OPENPGP) => Ok(SigningFormat::Openpgp),
        Some(SSH) => Ok(SigningFormat::Ssh),
        Some(X509) => Ok(SigningFormat::X509),
        Some(_) => Err(invalid("unsupported Git signing format")),
    }
}

fn identity_values(config: &Config) -> Result<IdentityValues, Error> {
    Ok(IdentityValues {
        name: optional(config, USER_NAME_KEY)?,
        email: optional(config, USER_EMAIL_KEY)?,
    })
}

fn values(config: &Config) -> Result<SigningValues, Error> {
    Ok(SigningValues {
        identity: identity_values(config)?,
        format: format(config)?,
        key: optional(config, KEY_KEY)?,
        commit_sign: enabled(config, COMMIT_KEY)?,
        tag_sign: enabled(config, TAG_KEY)?,
        gpg_program: optional(config, PROGRAM_KEY)?,
        ssh_program: optional(config, SSH_PROGRAM_KEY)?,
    })
}

fn included_from(entry: &ConfigEntry<'_>) -> Option<String> {
    (entry.include_depth() > 0).then(|| entry.origin_path().map(str::to_owned)).flatten()
}

fn sourced(config: &Config, key: &str) -> Result<SourcedSigningValue, Error> {
    match config.get_entry(key) {
        Ok(entry) => Ok(SourcedSigningValue {
            value: if entry.has_value() {
                Some(entry.value().map_err(|error| git_err(OPERATION, error))?.to_owned())
            } else {
                Some(TRUE.to_owned())
            },
            level: match included_from(&entry) {
                Some(file) => Some(file),
                None => Some(
                    match entry.level() {
                        ConfigLevel::Local | ConfigLevel::Worktree => LOCAL_LEVEL,
                        ConfigLevel::Global | ConfigLevel::XDG => GLOBAL_LEVEL,
                        ConfigLevel::System => SYSTEM_LEVEL,
                        ConfigLevel::App | ConfigLevel::Highest => APPLICATION_LEVEL,
                    }
                    .to_owned(),
                ),
            },
        }),
        Err(error) if error.code() == ErrorCode::NotFound => {
            Ok(SourcedSigningValue { value: None, level: None })
        }
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn sourced_with_default(
    config: &Config,
    key: &str,
    default: &str,
) -> Result<SourcedSigningValue, Error> {
    let mut value = sourced(config, key)?;
    if value.value.is_none() {
        value.value = Some(default.to_owned());
    }
    Ok(value)
}

fn sourced_bool(config: &Config, key: &str) -> Result<SourcedSigningValue, Error> {
    let mut value = sourced(config, key)?;
    value.value = Some(if enabled(config, key)? { TRUE } else { FALSE }.to_owned());
    Ok(value)
}

pub fn get_signing_settings(
    repo_path: Option<&str>,
    environment: GitEnvironmentPolicy,
) -> Result<SigningSettings, Error> {
    let global = values(&crate::caller_config::global_files(None, false)?)?;
    let mut local = None;
    let effective = match repo_path {
        Some(path) => {
            let repo = crate::caller_config::open(path, environment)?;
            let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
            let own = config.open_level(ConfigLevel::Local);
            local = Some(identity_values(&own.map_err(|error| git_err(OPERATION, error))?)?);
            Some(EffectiveSigningValues {
                name: sourced(&config, USER_NAME_KEY)?,
                email: sourced(&config, USER_EMAIL_KEY)?,
                format: sourced_with_default(&config, FORMAT_KEY, OPENPGP)?,
                key: sourced(&config, KEY_KEY)?,
                commit_sign: sourced_bool(&config, COMMIT_KEY)?,
                tag_sign: sourced_bool(&config, TAG_KEY)?,
                gpg_program: sourced(&config, PROGRAM_KEY)?,
                ssh_program: sourced(&config, SSH_PROGRAM_KEY)?,
            })
        }
        None => None,
    };
    Ok(SigningSettings { global, local, effective })
}

fn valid_program(value: &str) -> bool {
    let path = std::path::Path::new(value);
    !value.is_empty()
        && !value.chars().any(char::is_control)
        && !path.components().any(|part| part == std::path::Component::ParentDir)
        && (!value.contains(std::path::MAIN_SEPARATOR) || path.is_absolute())
}

fn identity_key(key: &str) -> Option<&'static str> {
    [USER_NAME_KEY, USER_EMAIL_KEY].into_iter().find(|identity| identity.eq_ignore_ascii_case(key))
}

pub(crate) fn refuse_included(config: &Config, key: &str) -> Result<(), Error> {
    let Some(key) = identity_key(key) else { return Ok(()) };
    match config.get_entry(key) {
        Ok(entry) if entry.include_depth() > 0 => {
            Err(Error::SettingsEdit { key, reason: SettingsEditRejection::DefinedElsewhere })
        }
        Ok(_) => Ok(()),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

pub fn check_identity_value(repo_path: Option<&str>, key: &str, value: &str) -> Result<(), Error> {
    if value.chars().any(char::is_control) {
        return Err(invalid("invalid commit identity value"));
    }
    match repo_path {
        Some(path) => refuse_included(&crate::local_config::local_config(path)?, key),
        None => refuse_included(&crate::caller_config::global_files(None, true)?, key),
    }
}

pub fn set_repository_identity_value(repo_path: &str, key: &str, value: &str) -> Result<(), Error> {
    if identity_key(key).is_none() || value.chars().any(char::is_control) {
        return Err(invalid("invalid commit identity value"));
    }
    if value.is_empty() {
        crate::local_config::unset_local_config_value(repo_path, key).map(drop)
    } else {
        crate::local_config::set_local_config_value(repo_path, key, value, false)
    }
}

pub fn included_local_value_source(repo_path: &str, key: &str) -> Result<Option<String>, Error> {
    match crate::local_config::local_config(repo_path)?.get_entry(key) {
        Ok(entry) => Ok(included_from(&entry)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

pub fn set_global_signing_value(key: &str, value: &str) -> Result<(), Error> {
    let global = crate::caller_config::global_files(None, true)?;
    refuse_included(&global, key)?;
    let resettable =
        matches!(key, FORMAT_KEY | COMMIT_KEY | TAG_KEY | KEY_KEY | PROGRAM_KEY | SSH_PROGRAM_KEY)
            || identity_key(key).is_some();
    let reset = resettable && value.is_empty();
    let mut removed = Vec::new();
    (|| loop {
        let level = match global.get_entry(key) {
            Ok(entry) => entry.level(),
            Err(error) if error.code() == ErrorCode::NotFound && reset => return Ok(()),
            Err(error) if error.code() == ErrorCode::NotFound => ConfigLevel::Global,
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        let mut config = global.open_level(level).map_err(|error| git_err(OPERATION, error))?;
        match key {
            FORMAT_KEY if matches!(value, OPENPGP | SSH | X509) => config.set_str(key, value),
            COMMIT_KEY | TAG_KEY if matches!(value, TRUE | FALSE) => config.set_str(key, value),
            _ if reset => config.remove(key),
            KEY_KEY | USER_NAME_KEY | USER_EMAIL_KEY if !value.chars().any(char::is_control) => {
                config.set_str(key, value)
            }
            PROGRAM_KEY | SSH_PROGRAM_KEY if valid_program(value) => config.set_str(key, value),
            _ => return Err(invalid("invalid signing configuration value")),
        }
        .map_err(|error| git_err(OPERATION, error))?;
        if !reset {
            return Ok(());
        }
        removed.push(level);
    })()
    .map_err(|error| {
        if removed.is_empty() {
            error
        } else {
            invalid(&format!(
                "reset {key} removed definitions at {removed:?} before failing: {error}"
            ))
        }
    })
}
