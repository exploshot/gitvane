use std::fmt;

use reqwest::Url;
use shared_errors::{Error, Result};

pub const HTTPS_SCHEME: &str = "https";
pub const MAX_ORIGIN_BYTES: usize = 512;
pub const MAX_REQUEST_URL_BYTES: usize = 8_192;
pub const MAX_BASE_PATH_SEGMENTS: usize = 8;

const PATH_SEPARATOR: char = '/';
const PARENT_SEGMENT: &str = "..";
const CURRENT_SEGMENT: &str = ".";
const INSECURE_ORIGIN: &str = "provider origin must use https";
const MALFORMED_ORIGIN: &str = "provider origin is malformed";
const EMBEDDED_CREDENTIAL: &str = "provider origin must not embed credentials";
const UNSUPPORTED_ORIGIN_COMPONENT: &str =
    "provider origin must not carry a query string or fragment";
const UNSUPPORTED_BASE_PATH: &str = "provider origin base path is not supported";
const CROSS_ORIGIN: &str = "url does not belong to the configured provider origin";
const INVALID_GITLAB_API_ORIGIN: &str = "GitLab API origin must end in /api/v4";
const GITLAB_REST_SUFFIX: &str = "/api/v4";
const GITLAB_GRAPHQL_SUFFIX: &str = "/api/graphql";
const GHES_REST_SUFFIX: &str = "/api/v3";
const GHES_GRAPHQL_SUFFIX: &str = "/api/graphql";
const INVALID_GHES_API_ORIGIN: &str = "GitHub Enterprise Server API origin must end in /api/v3";

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct InstanceOrigin {
    host: String,
    port: u16,
    base_path: String,
}

impl fmt::Debug for InstanceOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.canonical())
    }
}

impl fmt::Display for InstanceOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.canonical())
    }
}

fn refused(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

impl InstanceOrigin {
    pub fn parse(raw: &str) -> Result<Self> {
        if raw.is_empty() || raw.len() > MAX_ORIGIN_BYTES || raw.chars().any(char::is_control) {
            return Err(refused(MALFORMED_ORIGIN));
        }
        let url = Url::parse(raw).map_err(|_| refused(MALFORMED_ORIGIN))?;
        if url.scheme() != HTTPS_SCHEME {
            return Err(refused(INSECURE_ORIGIN));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(refused(EMBEDDED_CREDENTIAL));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(refused(UNSUPPORTED_ORIGIN_COMPONENT));
        }
        let host = url.host_str().ok_or_else(|| refused(MALFORMED_ORIGIN))?.to_ascii_lowercase();
        let port = url.port_or_known_default().ok_or_else(|| refused(MALFORMED_ORIGIN))?;
        Ok(Self { host, port, base_path: normalized_base_path(url.path())? })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn base_path(&self) -> &str {
        &self.base_path
    }

    pub fn canonical(&self) -> String {
        format!("{HTTPS_SCHEME}://{}:{}{}", self.host, self.port, self.base_path)
    }

    pub fn gitlab_rest_prefix(&self) -> Result<&str> {
        self.base_path
            .strip_suffix(GITLAB_REST_SUFFIX)
            .ok_or_else(|| refused(INVALID_GITLAB_API_ORIGIN))
    }

    pub fn gitlab_graphql_url(&self) -> Result<Url> {
        let prefix = self.gitlab_rest_prefix()?;
        let mut url = Url::parse(&self.canonical()).map_err(|_| refused(MALFORMED_ORIGIN))?;
        url.set_path(&format!("{prefix}{GITLAB_GRAPHQL_SUFFIX}"));
        Ok(url)
    }

    pub fn ghes_rest_prefix(&self) -> Result<&str> {
        self.base_path
            .strip_suffix(GHES_REST_SUFFIX)
            .ok_or_else(|| refused(INVALID_GHES_API_ORIGIN))
    }

    pub fn ghes_graphql_url(&self) -> Result<Url> {
        let prefix = self.ghes_rest_prefix()?;
        let mut url = Url::parse(&self.canonical()).map_err(|_| refused(MALFORMED_ORIGIN))?;
        url.set_path(&format!("{prefix}{GHES_GRAPHQL_SUFFIX}"));
        Ok(url)
    }

    pub fn is_ghes_graphql_url(&self, url: &Url) -> bool {
        self.base_path.strip_suffix(GHES_REST_SUFFIX).is_some_and(|prefix| {
            url.scheme() == HTTPS_SCHEME
                && url.username().is_empty()
                && url.password().is_none()
                && url.host_str() == Some(self.host.as_str())
                && url.port_or_known_default() == Some(self.port)
                && url.path() == format!("{prefix}{GHES_GRAPHQL_SUFFIX}")
        })
    }

    pub fn resolve(&self, segments: &[&str], query: &[(&str, String)]) -> Result<Url> {
        let mut url = Url::parse(&self.canonical()).map_err(|_| refused(MALFORMED_ORIGIN))?;
        {
            let mut path = url.path_segments_mut().map_err(|_| refused(MALFORMED_ORIGIN))?;
            path.pop_if_empty();
            for segment in segments {
                if segment.is_empty()
                    || matches!(*segment, "." | "..")
                    || segment.contains('\\')
                    || segment.chars().any(char::is_control)
                {
                    return Err(refused(MALFORMED_ORIGIN));
                }
                path.push(segment);
            }
        }
        if !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (name, value) in query {
                pairs.append_pair(name, value);
            }
        }
        self.accept(&url)
    }

    pub fn accept(&self, url: &Url) -> Result<Url> {
        if self.contains(url) { Ok(url.clone()) } else { Err(refused(CROSS_ORIGIN)) }
    }

    pub fn contains(&self, url: &Url) -> bool {
        let same_authority = url.as_str().len() <= MAX_REQUEST_URL_BYTES
            && url.scheme() == HTTPS_SCHEME
            && url.username().is_empty()
            && url.password().is_none()
            && url.host_str().map(str::to_ascii_lowercase).as_deref() == Some(self.host.as_str())
            && url.port_or_known_default() == Some(self.port);
        if !same_authority {
            return false;
        }
        let path = url.path();
        let within_base = self.base_path.is_empty()
            || path == self.base_path
            || path.starts_with(&format!("{}{PATH_SEPARATOR}", self.base_path));
        within_base
            && !path.split(PATH_SEPARATOR).any(|segment| segment == PARENT_SEGMENT)
            && url.fragment().is_none()
    }
}

fn normalized_base_path(path: &str) -> Result<String> {
    let trimmed = path.trim_end_matches(PATH_SEPARATOR);
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let segments: Vec<&str> =
        trimmed.trim_start_matches(PATH_SEPARATOR).split(PATH_SEPARATOR).collect();
    let supported = segments.len() <= MAX_BASE_PATH_SEGMENTS
        && segments.iter().all(|segment| {
            !segment.is_empty()
                && *segment != PARENT_SEGMENT
                && *segment != CURRENT_SEGMENT
                && !segment.contains('%')
        });
    if !supported {
        return Err(refused(UNSUPPORTED_BASE_PATH));
    }
    Ok(format!("{PATH_SEPARATOR}{}", segments.join("/")))
}
