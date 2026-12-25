use std::path::PathBuf;

use git2::Config;
use shared_errors::Error;
use url::Url;

use crate::credential_config::applies_to;
use crate::git_environment::optional_config;
use crate::repository::git_err;

const OPERATION: &str = "http_settings";
const HTTP_ENTRIES: &str = "^http\\.";
const HTTP_PREFIX: &str = "http.";
const PROXY: &str = "proxy";
const CERTIFICATE_FILE: &str = "sslcainfo";
const CERTIFICATE_DIRECTORY: &str = "sslcapath";
const CERTIFICATE_FILE_VARIABLE: &str = "GIT_SSL_CAINFO";
const CERTIFICATE_DIRECTORY_VARIABLE: &str = "GIT_SSL_CAPATH";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct HttpSettings {
    pub proxy: Option<String>,
    pub certificate_file: Option<PathBuf>,
    pub certificate_directory: Option<PathBuf>,
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

pub(crate) fn http_settings(
    config: &Config,
    remote_name: Option<&str>,
    address: &Url,
) -> Result<HttpSettings, Error> {
    let of_remote = match remote_name {
        Some(name) => {
            optional_config(config.get_string(&format!("remote.{name}.{PROXY}")), OPERATION)?
        }
        None => None,
    };
    Ok(HttpSettings {
        proxy: match of_remote {
            Some(proxy) => Some(proxy),
            None => scoped(config, address, PROXY)?
                .map(|key| config.get_string(&key).map_err(failed))
                .transpose()?,
        },
        certificate_file: location(config, address, CERTIFICATE_FILE_VARIABLE, CERTIFICATE_FILE)?,
        certificate_directory: location(
            config,
            address,
            CERTIFICATE_DIRECTORY_VARIABLE,
            CERTIFICATE_DIRECTORY,
        )?,
    })
}

fn location(
    config: &Config,
    address: &Url,
    variable: &str,
    key: &str,
) -> Result<Option<PathBuf>, Error> {
    if let Some(path) = std::env::var_os(variable) {
        return Ok(Some(path.into()));
    }
    let configured = scoped(config, address, key)?
        .map(|key| config.get_path(&key).map_err(failed))
        .transpose()?;
    Ok(configured.filter(|path| !path.as_os_str().is_empty()))
}

fn scoped(config: &Config, address: &Url, wanted: &str) -> Result<Option<String>, Error> {
    let mut selected: Option<(usize, String)> = None;
    let mut entries = config.entries(Some(HTTP_ENTRIES)).map_err(failed)?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(failed)?;
        let name = entry.name().map_err(failed)?;
        let Some(name) = name.strip_prefix(HTTP_PREFIX) else { continue };
        let (weight, key) = match name.rsplit_once('.') {
            Some((pattern, key)) if applies_to(pattern, address) => (pattern.len(), key),
            Some(_) => continue,
            None => (0, name),
        };
        if key == wanted
            && entry.has_value()
            && selected.as_ref().is_none_or(|(chosen, _)| *chosen <= weight)
        {
            selected = Some((weight, format!("{HTTP_PREFIX}{name}")));
        }
    }
    Ok(selected.map(|(_, key)| key))
}
