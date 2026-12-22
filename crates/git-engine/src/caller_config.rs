use std::{env, path::PathBuf};

use git2::{Config, ConfigLevel, ErrorCode, Repository};
use shared_errors::Error;

use super::git_environment::GitEnvironmentPolicy;

const OPERATION: &str = "caller_config";
const INVALID_ENVIRONMENT: &str = "invalid Git caller configuration environment";
const COUNT: &str = "GIT_CONFIG_COUNT";
const PARAMETERS: &str = "GIT_CONFIG_PARAMETERS";
const SYSTEM: &str = "GIT_CONFIG_SYSTEM";
const GLOBAL: &str = "GIT_CONFIG_GLOBAL";
const NOSYSTEM: &str = "GIT_CONFIG_NOSYSTEM";
const WORKTREE: &str = "extensions.worktreeConfig";

fn failure(error: git2::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.message().to_owned() }
}

fn invalid() -> Error {
    Error::Validation { reason: INVALID_ENVIRONMENT.to_owned() }
}

fn variable(name: &str) -> Result<Option<String>, Error> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(invalid()),
    }
}

pub(crate) fn load(repo: &Repository, policy: GitEnvironmentPolicy) -> Result<Config, Error> {
    let existing = repo.config().map_err(failure)?;
    if policy == GitEnvironmentPolicy::ScrubInherited {
        return Ok(existing);
    }
    match existing.open_level(ConfigLevel::App) {
        Ok(_) => return Ok(existing),
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(failure(error)),
    }
    let mut config = Config::new().map_err(failure)?;
    let no_system = variable(NOSYSTEM)?.map(Config::parse_bool).transpose().map_err(failure)?;
    if no_system != Some(true) {
        add_file(&mut config, repo, env_path(SYSTEM, Config::find_system), ConfigLevel::System)?;
    }
    if env::var_os(GLOBAL).is_none() {
        add_file(&mut config, repo, Config::find_xdg(), ConfigLevel::XDG)?;
    }
    add_file(&mut config, repo, env_path(GLOBAL, Config::find_global), ConfigLevel::Global)?;
    add_file(&mut config, repo, Ok(repo.commondir().join("config")), ConfigLevel::Local)?;
    match config.get_bool(WORKTREE) {
        Ok(true) => add_file(
            &mut config,
            repo,
            Ok(repo.path().join("config.worktree")),
            ConfigLevel::Worktree,
        )?,
        Ok(false) => {}
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(failure(error)),
    }
    let mut contents = String::new();
    if let Some(count) = variable(COUNT)?.filter(|count| !count.is_empty()) {
        let count = count
            .trim_start_matches(|c: char| c.is_ascii_whitespace())
            .parse::<u32>()
            .map_err(|_| invalid())?;
        if count > i32::MAX as u32 {
            return Err(invalid());
        }
        for index in 0..count {
            let key = variable(&format!("GIT_CONFIG_KEY_{index}"))?.ok_or_else(invalid)?;
            let value = variable(&format!("GIT_CONFIG_VALUE_{index}"))?.ok_or_else(invalid)?;
            append(&mut contents, &key, Some(&value))?;
        }
    }
    if let Some(parameters) = variable(PARAMETERS)? {
        let mut input = parameters.as_str();
        while !input.trim_start().is_empty() {
            input = input.trim_start();
            let key = unquote(&mut input)?;
            if let Some(rest) = input.strip_prefix('=') {
                input = rest;
                let value = if input.starts_with('\'') { Some(unquote(&mut input)?) } else { None };
                append(&mut contents, &key, value.as_deref())?;
            } else {
                let (key, value) = match key.split_once('=') {
                    Some((key, value)) => (key, Some(value)),
                    None => (key.as_str(), None),
                };
                append(&mut contents, key, value)?;
            }
            if !input.is_empty() && !input.starts_with(char::is_whitespace) {
                return Err(invalid());
            }
        }
    }
    config.add_buffer_with_repo(&contents, ConfigLevel::App, repo).map_err(failure)?;
    repo.set_config(&config).map_err(failure)?;
    Ok(config)
}

fn env_path(
    name: &str,
    find: fn() -> Result<PathBuf, git2::Error>,
) -> Result<PathBuf, git2::Error> {
    match env::var_os(name) {
        Some(path) => Ok(path.into()),
        None => find(),
    }
}

fn add_file(
    config: &mut Config,
    repo: &Repository,
    path: Result<PathBuf, git2::Error>,
    level: ConfigLevel,
) -> Result<(), Error> {
    match path {
        Ok(path) => config.add_file_with_repo(&path, level, false, repo).map_err(failure),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(failure(error)),
    }
}

fn unquote(input: &mut &str) -> Result<String, Error> {
    *input = input.strip_prefix('\'').ok_or_else(invalid)?;
    let mut value = String::new();
    loop {
        let end = input.find('\'').ok_or_else(invalid)?;
        value.push_str(&input[..end]);
        *input = &input[end + 1..];
        if let Some(rest) = input.strip_prefix("\\'\'") {
            value.push('\'');
            *input = rest;
        } else if let Some(rest) = input.strip_prefix("\\\\'") {
            value.push('\\');
            *input = rest;
        } else {
            return Ok(value);
        }
    }
}

fn escaped(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
        .replace('\u{8}', "\\b")
}

fn append(contents: &mut String, key: &str, value: Option<&str>) -> Result<(), Error> {
    let (section, rest) = key.split_once('.').ok_or_else(invalid)?;
    let (subsection, name) = match rest.rsplit_once('.') {
        Some((subsection, name)) => (Some(subsection), name),
        None => (None, rest),
    };
    let valid = |part: &str| {
        !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    if !valid(section) || !valid(name) || !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err(invalid());
    }
    contents.push_str(&format!("[{section}"));
    if let Some(subsection) = subsection {
        contents.push_str(&format!(" \"{}\"", escaped(subsection)));
    }
    contents.push_str(&format!("]\n{name}"));
    if let Some(value) = value {
        contents.push_str(&format!(" = \"{}\"", escaped(value)));
    }
    contents.push('\n');
    Ok(())
}
