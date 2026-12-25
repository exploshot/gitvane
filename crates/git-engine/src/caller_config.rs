use std::{env, path::PathBuf};

use git2::{Config, ConfigLevel, ErrorClass, ErrorCode, Repository};
use shared_errors::Error;

use super::git_environment::GitEnvironmentPolicy;

const OPERATION: &str = "caller_config";
const INVALID_ENVIRONMENT: &str = "invalid Git caller configuration environment";
const COUNT: &str = "GIT_CONFIG_COUNT";
const PARAMETERS: &str = "GIT_CONFIG_PARAMETERS";
const SYSTEM: &str = "GIT_CONFIG_SYSTEM";
const GLOBAL: &str = "GIT_CONFIG_GLOBAL";
const NOSYSTEM: &str = "GIT_CONFIG_NOSYSTEM";
const HOME: &str = "HOME";
const GLOBAL_FILE: &str = ".gitconfig";
const BUNDLED_CONFIGS: [&str; 3] = [
    "/Library/Developer/CommandLineTools/usr/share/git-core/gitconfig",
    "/Applications/Xcode.app/Contents/Developer/usr/share/git-core/gitconfig",
    "/opt/homebrew/etc/gitconfig",
];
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

pub(crate) fn global_files(repo: Option<&Repository>, writable: bool) -> Result<Config, Error> {
    let mut config = Config::new().map_err(failure)?;
    if env::var_os(GLOBAL).is_none() {
        add_file(&mut config, repo, Config::find_xdg(), ConfigLevel::XDG)?;
    }
    let global = match env_path(GLOBAL, Config::find_global) {
        Err(error) if writable && error.code() == ErrorCode::NotFound => {
            Ok(PathBuf::from(env::var_os(HOME).ok_or_else(invalid)?).join(GLOBAL_FILE))
        }
        result => result,
    };
    add_file(&mut config, repo, global, ConfigLevel::Global)?;
    Ok(config)
}

pub(crate) fn load(
    repo: Option<&Repository>,
    policy: GitEnvironmentPolicy,
) -> Result<Config, Error> {
    load_with(repo, policy, "")
}

pub(crate) fn load_with(
    repo: Option<&Repository>,
    policy: GitEnvironmentPolicy,
    overrides: &str,
) -> Result<Config, Error> {
    if let Some(repo) = repo {
        let mut config = repo.config().map_err(failure)?;
        if policy == GitEnvironmentPolicy::ScrubInherited {
            if !overrides.is_empty() {
                config
                    .add_buffer_with_repo(overrides, ConfigLevel::App, Some(repo))
                    .map_err(failure)?;
            }
            return Ok(config);
        }
        match config.open_level(ConfigLevel::App) {
            Ok(_) => return Ok(config),
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(failure(error)),
        }
    } else if policy == GitEnvironmentPolicy::ScrubInherited {
        return Config::open_default().map_err(failure);
    }
    let mut config = global_files(repo, false)?;
    if !system_disabled()? {
        add_file(&mut config, repo, env_path(SYSTEM, Config::find_system), ConfigLevel::System)?;
    }
    if let Some(repo) = repo {
        add_file(&mut config, Some(repo), Ok(repo.commondir().join("config")), ConfigLevel::Local)?;
        let local = config.open_level(ConfigLevel::Local).map_err(failure)?;
        match local.get_bool(WORKTREE) {
            Ok(true) => add_file(
                &mut config,
                Some(repo),
                Ok(repo.path().join("config.worktree")),
                ConfigLevel::Worktree,
            )?,
            Ok(false) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(failure(error)),
        }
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
                append(&mut contents, key.trim(), value)?;
            }
            if !input.is_empty() && !input.starts_with(char::is_whitespace) {
                return Err(invalid());
            }
        }
    }
    contents.push_str(overrides);
    config.add_buffer_with_repo(&contents, ConfigLevel::App, repo).map_err(failure)?;
    Ok(config)
}

fn system_disabled() -> Result<bool, Error> {
    let disabled = variable(NOSYSTEM)?.map(Config::parse_bool).transpose().map_err(failure)?;
    Ok(disabled == Some(true))
}

pub(crate) fn bundled_defaults() -> Result<Config, Error> {
    let mut config = Config::new().map_err(failure)?;
    if env::var_os(SYSTEM).is_none()
        && !system_disabled()?
        && let Some(path) =
            BUNDLED_CONFIGS.into_iter().map(PathBuf::from).find(|path| path.is_file())
    {
        add_file(&mut config, None, Ok(path), ConfigLevel::System)?;
    }
    Ok(config)
}

pub(crate) fn open(path: &str, policy: GitEnvironmentPolicy) -> Result<Repository, Error> {
    let repo = super::repository::open_repository(path)?;
    apply(&repo, policy)?;
    Ok(repo)
}

pub(crate) fn apply(repo: &Repository, policy: GitEnvironmentPolicy) -> Result<(), Error> {
    repo.set_config(&load(Some(repo), policy)?).map_err(failure)
}

pub(crate) fn signature(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    author: bool,
) -> Result<git2::Signature<'static>, git2::Error> {
    if policy == GitEnvironmentPolicy::HonourCaller {
        return if author { repo.author_from_env() } else { repo.committer_from_env() };
    }
    let config = repo.config()?;
    let role = if author { "author" } else { "committer" };
    let field = |key: &str| match config.get_string(&format!("{role}.{key}")) {
        Err(error) if error.code() == ErrorCode::NotFound => {
            config.get_string(&format!("user.{key}"))
        }
        result => result,
    };
    git2::Signature::now(&field("name")?, &field("email")?)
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
    repo: Option<&Repository>,
    path: Result<PathBuf, git2::Error>,
    level: ConfigLevel,
) -> Result<(), Error> {
    match path {
        Ok(path) if path.as_os_str().is_empty() => Ok(()),
        Ok(path) => match repo {
            Some(repo) => config.add_file_with_repo(&path, level, false, repo),
            None => config.add_file(&path, level, false),
        }
        .map_err(|error| config_file_error(&path, error)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(failure(error)),
    }
}

fn config_file_error(path: &std::path::Path, error: git2::Error) -> Error {
    match error.class() {
        ErrorClass::Os | ErrorClass::Filesystem => {
            Error::GitConfigurationUnreadable { path: path.to_path_buf() }
        }
        _ => failure(error),
    }
}

fn unquote(input: &mut &str) -> Result<String, Error> {
    *input = input.strip_prefix('\'').ok_or_else(invalid)?;
    let mut value = String::new();
    loop {
        let end = input.find('\'').ok_or_else(invalid)?;
        value.push_str(&input[..end]);
        *input = &input[end + 1..];
        let mut rest = input.chars();
        match (rest.next(), rest.next(), rest.next()) {
            (Some('\\'), Some(quoted @ ('\'' | '!')), Some('\'')) => {
                value.push(quoted);
                *input = rest.as_str();
            }
            _ => return Ok(value),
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
    if key.contains('\n') {
        return Err(invalid());
    }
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
