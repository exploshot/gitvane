use std::path::Path;

use git2::{Config, ConfigLevel};
use shared_errors::Error;
use url::Url;

use crate::caller_config;
use crate::git_environment::{GitEnvironmentPolicy, optional_config};
use crate::repository::{git_err, open_for_configuration};

const OPERATION: &str = "credential_config";
const CREDENTIAL_ENTRIES: &str = "^credential\\.";
const CREDENTIAL_PREFIX: &str = "credential.";
const KEY_SEPARATOR: char = '.';
const HELPER_KEY: &str = "helper";
const USERNAME_KEY: &str = "username";
const HTTP_PATH_KEY: &str = "usehttppath";
const ASK_PROGRAM: &str = "core.askPass";
const SCHEME_SEPARATOR: &str = "://";
const PATH_SEPARATOR: char = '/';
const LABEL_SEPARATOR: char = '.';
const ANY_LABEL: &str = "*";
const INVALID_REMOTE_URL: &str = "the credential request address is invalid";
const BUNDLED_CONFIGS: [&str; 3] = [
    "/Library/Developer/CommandLineTools/usr/share/git-core/gitconfig",
    "/Applications/Xcode.app/Contents/Developer/usr/share/git-core/gitconfig",
    "/opt/homebrew/etc/gitconfig",
];
const REPOSITORY_LEVELS: [ConfigLevel; 2] = [ConfigLevel::Local, ConfigLevel::Worktree];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CredentialConfig {
    pub helpers: Vec<String>,
    pub username: Option<String>,
    pub use_http_path: bool,
    pub ask_program: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryHelpers {
    Admitted,
    Ignored,
}

pub fn credential_config(
    repository: &Path,
    remote_url: &str,
    repository_helpers: RepositoryHelpers,
) -> Result<CredentialConfig, Error> {
    let remote = Url::parse(remote_url)
        .map_err(|_| Error::Validation { reason: INVALID_REMOTE_URL.to_owned() })?;
    let repository = open_for_configuration(repository)?;
    let config = caller_config::load(repository.as_ref(), GitEnvironmentPolicy::HonourCaller)?;
    let mut selected = CredentialConfig {
        ask_program: optional_config(config.get_string(ASK_PROGRAM), OPERATION)?,
        ..CredentialConfig::default()
    };
    for config in [&bundled_defaults()?, &config] {
        add_entries(&mut selected, config, &remote, repository_helpers)?;
    }
    Ok(selected)
}

fn bundled_defaults() -> Result<Config, Error> {
    let failed = |error| git_err(OPERATION, error);
    let mut config = Config::new().map_err(failed)?;
    if std::env::var_os(caller_config::SYSTEM).is_none()
        && !caller_config::system_disabled()?
        && let Some(path) = BUNDLED_CONFIGS.into_iter().map(Path::new).find(|path| path.is_file())
    {
        config.add_file(path, ConfigLevel::System, false).map_err(failed)?;
    }
    Ok(config)
}

fn add_entries(
    selected: &mut CredentialConfig,
    config: &Config,
    remote: &Url,
    repository_helpers: RepositoryHelpers,
) -> Result<(), Error> {
    let failed = |error| git_err(OPERATION, error);
    let mut entries = config.entries(Some(CREDENTIAL_ENTRIES)).map_err(failed)?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(failed)?;
        let name = entry.name().map_err(failed)?;
        let Some(name) = name.strip_prefix(CREDENTIAL_PREFIX) else { continue };
        let key = match name.rsplit_once(KEY_SEPARATOR) {
            Some((pattern, key)) if applies_to(pattern, remote) => key,
            Some(_) => continue,
            None => name,
        };
        let value = if entry.has_value() { Some(entry.value().map_err(failed)?) } else { None };
        match (key, value) {
            (HELPER_KEY, Some("")) => selected.helpers.clear(),
            (HELPER_KEY, Some(_))
                if repository_helpers == RepositoryHelpers::Ignored
                    && REPOSITORY_LEVELS.contains(&entry.level()) => {}
            (HELPER_KEY, Some(helper)) => selected.helpers.push(helper.to_owned()),
            (USERNAME_KEY, Some(username)) => selected.username = Some(username.to_owned()),
            (HTTP_PATH_KEY, Some(value)) => {
                selected.use_http_path = Config::parse_bool(value).map_err(failed)?;
            }
            (HTTP_PATH_KEY, None) => selected.use_http_path = true,
            _ => {}
        }
    }
    Ok(())
}

pub(crate) type Specificity = (usize, usize, bool);

pub(crate) fn applies_to(pattern: &str, remote: &Url) -> bool {
    specificity(pattern, remote).is_some()
}

pub(crate) fn specificity(pattern: &str, remote: &Url) -> Option<Specificity> {
    let parsed = if pattern.contains(SCHEME_SEPARATOR) {
        Url::parse(pattern)
    } else {
        Url::parse(&format!("{}{SCHEME_SEPARATOR}{pattern}", remote.scheme()))
    };
    let pattern = parsed.ok()?;
    let path = pattern.path().trim_end_matches(PATH_SEPARATOR);
    let names_user = !pattern.username().is_empty();
    let applies = pattern.scheme() == remote.scheme()
        && pattern.port_or_known_default() == remote.port_or_known_default()
        && (!names_user || pattern.username() == remote.username())
        && remote
            .path()
            .strip_prefix(path)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(PATH_SEPARATOR));
    let named_labels = named_labels(pattern.host_str()?, remote.host_str()?)?;
    applies.then_some((named_labels, path.len(), names_user))
}

fn named_labels(pattern: &str, host: &str) -> Option<usize> {
    let host: Vec<&str> = host.split(LABEL_SEPARATOR).collect();
    let pattern: Vec<&str> = pattern.split(LABEL_SEPARATOR).collect();
    let matches = pattern.len() == host.len()
        && pattern.iter().zip(&host).all(|(wanted, label)| *wanted == ANY_LABEL || wanted == label);
    matches.then(|| pattern.iter().filter(|label| **label != ANY_LABEL).count())
}
