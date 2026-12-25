use std::path::PathBuf;

use git2::Config;
use shared_errors::Error;
use url::Url;

use crate::credential_config::{Specificity, specificity};
use crate::git_environment::optional_config;
use crate::repository::git_err;

const OPERATION: &str = "http_settings";
const HTTP_ENTRIES: &str = "^http\\.";
const HTTP_PREFIX: &str = "http.";
const KEY_SEPARATOR: char = '.';
const HEADER_SEPARATOR: char = ':';
const PROXY: &str = "proxy";
const HEADER: &str = "extraheader";
const VERIFY: &str = "sslverify";
const CERTIFICATE_FILE: &str = "sslcainfo";
const CERTIFICATE_DIRECTORY: &str = "sslcapath";
const CLIENT_CERTIFICATE: &str = "sslcert";
const CLIENT_KEY: &str = "sslkey";
const COOKIE_FILE: &str = "cookiefile";
const PATH_KEYS: [&str; 5] =
    [CERTIFICATE_FILE, CERTIFICATE_DIRECTORY, CLIENT_CERTIFICATE, CLIENT_KEY, COOKIE_FILE];
const CERTIFICATE_FILE_VARIABLE: &str = "GIT_SSL_CAINFO";
const CERTIFICATE_DIRECTORY_VARIABLE: &str = "GIT_SSL_CAPATH";
const CLIENT_CERTIFICATE_VARIABLE: &str = "GIT_SSL_CERT";
const CLIENT_KEY_VARIABLE: &str = "GIT_SSL_KEY";
const NO_VERIFY_VARIABLE: &str = "GIT_SSL_NO_VERIFY";
const NOT_UTF8: &str = "a configured http path is not valid UTF-8";

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ConnectionSettings {
    pub proxy: Option<String>,
    pub certificate_file: Option<PathBuf>,
    pub certificate_directory: Option<PathBuf>,
    pub client_certificate: Option<ClientCertificate>,
    pub accepts_any_certificate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClientCertificate {
    pub certificate: PathBuf,
    pub key: PathBuf,
}

#[derive(Default, PartialEq, Eq)]
pub struct HttpSettings {
    pub connection: ConnectionSettings,
    pub headers: Vec<(String, String)>,
    pub cookie_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Audience {
    Own,
    Named,
    Nobody,
}

struct Entry {
    pattern: Option<String>,
    key: String,
    value: Option<String>,
}

pub(crate) struct HttpConfig {
    entries: Vec<Entry>,
    remote_proxy: Option<String>,
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

impl HttpConfig {
    pub(crate) fn read(config: &Config, remote_name: Option<&str>) -> Result<Self, Error> {
        let remote_proxy = match remote_name {
            Some(name) => {
                optional_config(config.get_string(&format!("remote.{name}.{PROXY}")), OPERATION)?
            }
            None => None,
        };
        let mut read = Vec::new();
        let mut entries = config.entries(Some(HTTP_ENTRIES)).map_err(failed)?;
        while let Some(entry) = entries.next() {
            let entry = entry.map_err(failed)?;
            let full = entry.name().map_err(failed)?;
            let Some(name) = full.strip_prefix(HTTP_PREFIX) else { continue };
            let (pattern, key) = match name.rsplit_once(KEY_SEPARATOR) {
                Some((pattern, key)) => (Some(pattern.to_owned()), key),
                None => (None, name),
            };
            let value = if !entry.has_value() {
                None
            } else if PATH_KEYS.contains(&key) {
                let path = config.get_path(full).map_err(failed)?;
                let path = path.into_os_string().into_string();
                Some(path.map_err(|_| Error::Validation { reason: NOT_UTF8.to_owned() })?)
            } else {
                Some(entry.value().map_err(failed)?.to_owned())
            };
            read.push(Entry { pattern, key: key.to_owned(), value });
        }
        Ok(Self { entries: read, remote_proxy })
    }

    pub(crate) fn settings(
        &self,
        address: &Url,
        uses_remote_proxy: bool,
        audience: Audience,
    ) -> Result<HttpSettings, Error> {
        let proxy = match &self.remote_proxy {
            Some(proxy) if uses_remote_proxy => Some(proxy.clone()),
            _ => self.last(PROXY, address, Audience::Own),
        };
        let location = |variable: &str, key: &str, audience: Audience| {
            let named = match std::env::var_os(variable) {
                Some(path) if audience == Audience::Own => Some(PathBuf::from(path)),
                _ => self.last(key, address, audience).map(PathBuf::from),
            };
            named.filter(|path| !path.as_os_str().is_empty())
        };
        let certificate = location(CLIENT_CERTIFICATE_VARIABLE, CLIENT_CERTIFICATE, audience);
        let key = location(CLIENT_KEY_VARIABLE, CLIENT_KEY, audience);
        let client_certificate = certificate.map(|certificate| ClientCertificate {
            key: match key {
                Some(key) => key,
                None => certificate.clone(),
            },
            certificate,
        });
        let connection = ConnectionSettings {
            proxy,
            certificate_file: location(CERTIFICATE_FILE_VARIABLE, CERTIFICATE_FILE, Audience::Own),
            certificate_directory: location(
                CERTIFICATE_DIRECTORY_VARIABLE,
                CERTIFICATE_DIRECTORY,
                Audience::Own,
            ),
            client_certificate,
            accepts_any_certificate: audience != Audience::Nobody
                && self.accepts_any_certificate(address)?,
        };
        Ok(HttpSettings {
            connection,
            headers: self.headers(address, audience),
            cookie_file: match audience {
                Audience::Nobody => None,
                Audience::Own | Audience::Named => self
                    .last(COOKIE_FILE, address, Audience::Own)
                    .filter(|path| !path.is_empty())
                    .map(PathBuf::from),
            },
        })
    }

    fn accepts_any_certificate(&self, address: &Url) -> Result<bool, Error> {
        if std::env::var_os(NO_VERIFY_VARIABLE).is_some() {
            return Ok(true);
        }
        match self.last(VERIFY, address, Audience::Own) {
            Some(verifies) => Ok(!Config::parse_bool(verifies).map_err(failed)?),
            None => Ok(false),
        }
    }

    fn headers(&self, address: &Url, audience: Audience) -> Vec<(String, String)> {
        let mut headers = Vec::new();
        for header in self.matching(HEADER, address, audience) {
            if header.is_empty() {
                headers.clear();
            } else if let Some((name, value)) = header.split_once(HEADER_SEPARATOR) {
                headers.push((name.trim().to_owned(), value.trim().to_owned()));
            }
        }
        headers
    }

    fn last(&self, key: &str, address: &Url, audience: Audience) -> Option<String> {
        self.matching(key, address, audience).pop().map(str::to_owned)
    }

    fn matching(&self, key: &str, address: &Url, audience: Audience) -> Vec<&str> {
        let mut best: Option<Specificity> = None;
        let mut found = Vec::new();
        for entry in self.entries.iter().filter(|entry| entry.key == key) {
            let closeness = match &entry.pattern {
                _ if audience == Audience::Nobody => continue,
                None if audience == Audience::Named => continue,
                None => None,
                Some(pattern) => match specificity(pattern, address) {
                    Some(closeness) => Some(closeness),
                    None => continue,
                },
            };
            if closeness >= best
                && let Some(value) = &entry.value
            {
                best = closeness;
                found.push(value.as_str());
            }
        }
        found
    }
}
