use git_engine::{RemoteIdentity, RemoteScheme, is_scp_like_remote_url};
use shared_errors::{Error, Result};

const SCHEME_SEPARATOR: &str = "://";
const SCP_SEPARATOR: char = ':';
const PATH_SEPARATOR: char = '/';
const GIT_SUFFIX: &str = ".git";
const MIN_PATH_SEGMENTS: usize = 2;
const PARENT_SEGMENT: &str = "..";
const CURRENT_SEGMENT: &str = ".";
const PERCENT_SIGN: char = '%';
const FRAGMENT_SIGN: char = '#';
const QUERY_SIGN: char = '?';
pub const MALFORMED_REMOTE_PATH: &str =
    "remote URL path must contain a provider owner and repository name";
const TRAVERSAL_REMOTE_PATH: &str = "remote URL path must not contain a traversal segment";
const DECORATED_REMOTE_PATH: &str = "remote URL path must not carry a query or a fragment";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteRepositoryIdentity {
    host: String,
    port: u16,
    scheme: RemoteScheme,
    owner: String,
    name: String,
}

impl RemoteRepositoryIdentity {
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn is_ssh(&self) -> bool {
        self.scheme == RemoteScheme::Ssh
    }

    pub fn full_path(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

// see NGG-347: compares the full owner+name path, not just the host, so a
// self-managed base path never collapses two distinct repositories.
pub fn parse_remote_repository_identity(url: &str) -> Result<RemoteRepositoryIdentity> {
    let identity = RemoteIdentity::parse(url)?;
    let raw_path = remote_path(url)?;
    if raw_path.contains(FRAGMENT_SIGN) || raw_path.contains(QUERY_SIGN) {
        return Err(Error::Validation { reason: DECORATED_REMOTE_PATH.to_string() });
    }
    let trimmed = raw_path.trim_matches(PATH_SEPARATOR);
    let without_suffix = match trimmed.strip_suffix(GIT_SUFFIX) {
        Some(stripped) => stripped,
        None => trimmed,
    };
    let mut segments: Vec<&str> =
        without_suffix.split(PATH_SEPARATOR).filter(|segment| !segment.is_empty()).collect();
    if segments.iter().any(|segment| {
        *segment == PARENT_SEGMENT || *segment == CURRENT_SEGMENT || segment.contains(PERCENT_SIGN)
    }) {
        return Err(Error::Validation { reason: TRAVERSAL_REMOTE_PATH.to_string() });
    }
    if segments.len() < MIN_PATH_SEGMENTS {
        return Err(Error::Validation { reason: MALFORMED_REMOTE_PATH.to_string() });
    }
    let name = segments
        .pop()
        .ok_or_else(|| Error::Validation { reason: MALFORMED_REMOTE_PATH.to_string() })?;
    Ok(RemoteRepositoryIdentity {
        host: shared_types::canonical_forge_host(identity.host()).to_string(),
        port: identity.port(),
        scheme: identity.scheme(),
        // see NGG-347: multi-segment owners fold into one joined string, so a
        // self-managed base path can still collide two distinct repositories.
        owner: segments.join("/"),
        name: name.to_string(),
    })
}

fn remote_path(url: &str) -> Result<&str> {
    if let Some((_, remainder)) = url.split_once(SCHEME_SEPARATOR) {
        return match remainder.find(PATH_SEPARATOR) {
            Some(index) => Ok(&remainder[index..]),
            None => Err(Error::Validation { reason: MALFORMED_REMOTE_PATH.to_string() }),
        };
    }
    if is_scp_like_remote_url(url) {
        return match url.split_once(SCP_SEPARATOR) {
            Some((_, path)) => Ok(path),
            None => Err(Error::Validation { reason: MALFORMED_REMOTE_PATH.to_string() }),
        };
    }
    Err(Error::Validation { reason: MALFORMED_REMOTE_PATH.to_string() })
}
