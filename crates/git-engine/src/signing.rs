use git2::{Config, ConfigLevel, ErrorCode};
use shared_errors::Error;
use shared_types::{
    EffectiveSigningValues, SigningFormat, SigningSettings, SigningValues, SourcedSigningValue,
};

use crate::repository::{git_err, open_repository};

const OPERATION: &str = "signing_configuration";
const HOME_VARIABLE: &str = "HOME";
const GLOBAL_CONFIG_VARIABLE: &str = "GIT_CONFIG_GLOBAL";
const GLOBAL_CONFIG_FILE: &str = ".gitconfig";
pub const FORMAT_KEY: &str = "gpg.format";
pub const KEY_KEY: &str = "user.signingkey";
pub const COMMIT_KEY: &str = "commit.gpgsign";
pub const TAG_KEY: &str = "tag.gpgsign";
pub const PROGRAM_KEY: &str = "gpg.program";
pub const SSH_PROGRAM_KEY: &str = "gpg.ssh.program";
pub const OPENPGP: &str = "openpgp";
pub const SSH: &str = "ssh";
pub const X509: &str = "x509";
pub const TRUE: &str = "true";
pub const FALSE: &str = "false";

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

fn values(config: &Config) -> Result<SigningValues, Error> {
    Ok(SigningValues {
        format: format(config)?,
        key: optional(config, KEY_KEY)?,
        commit_sign: enabled(config, COMMIT_KEY)?,
        tag_sign: enabled(config, TAG_KEY)?,
        gpg_program: optional(config, PROGRAM_KEY)?,
        ssh_program: optional(config, SSH_PROGRAM_KEY)?,
    })
}

fn sourced(config: &Config, key: &str) -> Result<SourcedSigningValue, Error> {
    match config.get_entry(key) {
        Ok(entry) => Ok(SourcedSigningValue {
            value: if entry.has_value() {
                Some(entry.value().map_err(|error| git_err(OPERATION, error))?.to_owned())
            } else {
                Some(TRUE.to_owned())
            },
            level: Some(
                match entry.level() {
                    ConfigLevel::Local | ConfigLevel::Worktree => "local",
                    ConfigLevel::Global | ConfigLevel::XDG => "global",
                    ConfigLevel::System => "system",
                    ConfigLevel::App | ConfigLevel::Highest => "application",
                }
                .to_owned(),
            ),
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

fn global_config_path() -> Result<std::path::PathBuf, Error> {
    if let Some(path) = std::env::var_os(GLOBAL_CONFIG_VARIABLE) {
        return Ok(path.into());
    }
    let home =
        std::env::var_os(HOME_VARIABLE).ok_or_else(|| invalid("the home directory is not set"))?;
    Ok(std::path::Path::new(&home).join(GLOBAL_CONFIG_FILE))
}

fn global_level() -> Result<Config, Error> {
    let mut config = Config::new().map_err(|error| git_err(OPERATION, error))?;
    if std::env::var_os(GLOBAL_CONFIG_VARIABLE).is_none() {
        match Config::find_xdg() {
            Ok(path) => config
                .add_file(&path, ConfigLevel::XDG, false)
                .map_err(|error| git_err(OPERATION, error))?,
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OPERATION, error)),
        }
    }
    config
        .add_file(&global_config_path()?, ConfigLevel::Global, false)
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(config)
}

pub fn get_signing_settings(repo_path: Option<&str>) -> Result<SigningSettings, Error> {
    let global = values(&global_level()?)?;
    let effective = match repo_path {
        Some(path) => {
            let repo = open_repository(path)?;
            let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
            Some(EffectiveSigningValues {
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
    Ok(SigningSettings { global, effective })
}

fn valid_program(value: &str) -> bool {
    let path = std::path::Path::new(value);
    !value.is_empty()
        && !value.chars().any(char::is_control)
        && !path.components().any(|part| part == std::path::Component::ParentDir)
        && (!value.contains(std::path::MAIN_SEPARATOR) || path.is_absolute())
}

pub fn set_global_signing_value(key: &str, value: &str) -> Result<(), Error> {
    let global = global_level()?;
    let reset = matches!(key, KEY_KEY | PROGRAM_KEY | SSH_PROGRAM_KEY) && value.is_empty();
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
            KEY_KEY if !value.chars().any(char::is_control) => config.set_str(key, value),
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
