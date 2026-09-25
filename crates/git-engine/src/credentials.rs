use std::path::Path;
use std::sync::Arc;

use shared_errors::{Error, Result};

const ERASED_SECRET_BYTE: u8 = 0;
const SCHEME_SEPARATOR: &str = "://";
const HTTPS_SCHEME: &str = "https";
const SSH_SCHEME: &str = "ssh";
const HTTPS_DEFAULT_PORT: u16 = 443;
const SSH_DEFAULT_PORT: u16 = 22;
const USERINFO_SEPARATOR: char = '@';
const PORT_SEPARATOR: char = ':';
const PATH_SEPARATOR: char = '/';
const HOST_LABEL_SEPARATOR: char = '.';
const HOST_LABEL_HYPHEN: char = '-';
const IPV6_LITERAL_OPEN: char = '[';
const IPV6_LITERAL_CLOSE: char = ']';
const MIN_PORT: u16 = 1;
const MAX_HOST_LENGTH: usize = 253;
const MAX_HOST_LABEL_LENGTH: usize = 63;
const MALFORMED_REMOTE_URL: &str =
    "remote URL must not be empty or contain NUL or control characters";
pub const UNSUPPORTED_REMOTE_SCHEME: &str =
    "remote URL scheme is not supported; use an https://, ssh:// or scp-style remote";
const MALFORMED_REMOTE_HOST: &str = "remote URL host is malformed";
const UNSUPPORTED_IPV6_HOST: &str =
    "remote URL host is an IPv6 literal, which is not supported; use a hostname";
const MALFORMED_REMOTE_PORT: &str = "remote URL port is out of range";
const SSH_AGENT_UNAVAILABLE: &str = "SSH agent socket is unavailable";
const SSH_CREDENTIAL_UNSUPPORTED: &str = "credential source did not authorize SSH transport";
const SSH_AGENT_VARIABLE: &str = "SSH_AUTH_SOCK";

#[derive(Clone)]
pub struct SecretBytes(Vec<u8>);

impl From<Vec<u8>> for SecretBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

impl SecretBytes {
    pub(crate) fn as_bytes(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        self.as_bytes().fill(ERASED_SECRET_BYTE);
        std::hint::black_box(&mut self.0);
    }
}

#[derive(Clone)]
pub enum GitCredential {
    DefaultHelper,
    Username { username: String },
    SshAgent { username: String },
    UserPassPlaintext { username: String, secret: SecretBytes },
}

pub enum SshTransport {
    UserConfig,
    Agent { socket: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteScheme {
    Https,
    Ssh,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteIdentity {
    scheme: RemoteScheme,
    host: String,
    port: u16,
}

impl RemoteIdentity {
    pub(crate) fn new(scheme: RemoteScheme, host: String, port: u16) -> Self {
        Self { scheme, host, port }
    }

    pub fn parse(url: &str) -> Result<Self> {
        if url.is_empty() || url.as_bytes().contains(&0) || url.chars().any(char::is_control) {
            return Err(Error::Validation { reason: MALFORMED_REMOTE_URL.to_string() });
        }
        match url.split_once(SCHEME_SEPARATOR) {
            Some((scheme_name, remainder)) => {
                let scheme = scheme_from_name(scheme_name)?;
                let authority = without_ipv6_literal(up_to(remainder, PATH_SEPARATOR))?;
                let (host, port) =
                    split_host_and_port(after_userinfo(authority), default_port(scheme))?;
                Ok(Self::new(scheme, validated_host(host)?, port))
            }
            None => {
                if !url.contains(PORT_SEPARATOR) {
                    return Err(Error::Validation {
                        reason: UNSUPPORTED_REMOTE_SCHEME.to_string(),
                    });
                }
                let authority = without_ipv6_literal(up_to(url, PORT_SEPARATOR))?;
                let host = after_userinfo(authority);
                Ok(Self::new(RemoteScheme::Ssh, validated_host(host)?, SSH_DEFAULT_PORT))
            }
        }
    }

    pub fn scheme(&self) -> RemoteScheme {
        self.scheme
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn ssh_url_options(url: &str) -> (Option<&str>, Option<&str>) {
        if let Some(authority) = url
            .strip_prefix(SSH_SCHEME)
            .and_then(|remainder| remainder.strip_prefix(SCHEME_SEPARATOR))
        {
            let authority = up_to(authority, PATH_SEPARATOR);
            let (user, host_port) = match authority.rsplit_once(USERINFO_SEPARATOR) {
                Some((user, host_port)) => (Some(user), host_port),
                None => (None, authority),
            };
            return (user, host_port.rsplit_once(PORT_SEPARATOR).map(|(_, port)| port));
        }
        (up_to(url, PORT_SEPARATOR).split_once(USERINFO_SEPARATOR).map(|(user, _)| user), None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteIntent {
    Fetch,
    Push,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllowedCredentialKinds {
    pub default_helper: bool,
    pub username: bool,
    pub ssh_agent: bool,
    pub user_pass_plaintext: bool,
}

pub struct CredentialRequest {
    remote: RemoteIdentity,
    url: String,
    username_from_url: Option<String>,
    allowed: AllowedCredentialKinds,
    intent: RemoteIntent,
}

impl CredentialRequest {
    pub fn for_remote_url(
        url: &str,
        username_from_url: Option<&str>,
        allowed: AllowedCredentialKinds,
        intent: RemoteIntent,
    ) -> Result<Self> {
        let remote = RemoteIdentity::parse(url)?;
        Ok(Self::new(remote, url.to_owned(), username_from_url.map(str::to_owned), allowed, intent))
    }

    pub(crate) fn new(
        remote: RemoteIdentity,
        url: String,
        username_from_url: Option<String>,
        allowed: AllowedCredentialKinds,
        intent: RemoteIntent,
    ) -> Self {
        Self { remote, url, username_from_url, allowed, intent }
    }

    pub fn remote(&self) -> &RemoteIdentity {
        &self.remote
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn username_from_url(&self) -> Option<&str> {
        self.username_from_url.as_deref()
    }

    pub fn allowed(&self) -> AllowedCredentialKinds {
        self.allowed
    }

    pub fn intent(&self) -> RemoteIntent {
        self.intent
    }
}

pub trait CredentialSource: Send + Sync {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential>;

    fn authenticated(&self) {}
    fn interactive_credentials(&self) -> bool {
        false
    }

    fn ssh_transport(&self, request: &CredentialRequest) -> Result<SshTransport> {
        match self.credential(request)? {
            GitCredential::SshAgent { username }
                if request.username_from_url() == Some(username.as_str()) =>
            {
                let socket = std::env::var_os(SSH_AGENT_VARIABLE)
                    .and_then(|path| path.into_string().ok())
                    .filter(|path| std::path::Path::new(path).is_absolute())
                    .ok_or(Error::RemoteTransport { reason: SSH_AGENT_UNAVAILABLE })?;
                Ok(SshTransport::Agent { socket })
            }
            _ => Err(Error::RemoteTransport { reason: SSH_CREDENTIAL_UNSUPPORTED }),
        }
    }

    fn rejected(&self) {}

    fn take_warning(&self) -> Option<String> {
        None
    }
}

pub trait RepositoryCredentials: Send + Sync {
    fn for_repository(&self, repository: &Path) -> Arc<dyn CredentialSource>;
}

fn scheme_from_name(name: &str) -> Result<RemoteScheme> {
    match name {
        HTTPS_SCHEME => Ok(RemoteScheme::Https),
        SSH_SCHEME => Ok(RemoteScheme::Ssh),
        _ => Err(Error::Validation { reason: UNSUPPORTED_REMOTE_SCHEME.to_string() }),
    }
}

fn without_ipv6_literal(authority: &str) -> Result<&str> {
    if authority.contains(IPV6_LITERAL_OPEN) || authority.contains(IPV6_LITERAL_CLOSE) {
        return Err(Error::Validation { reason: UNSUPPORTED_IPV6_HOST.to_string() });
    }
    Ok(authority)
}

fn default_port(scheme: RemoteScheme) -> u16 {
    match scheme {
        RemoteScheme::Https => HTTPS_DEFAULT_PORT,
        RemoteScheme::Ssh => SSH_DEFAULT_PORT,
    }
}

fn up_to(value: &str, separator: char) -> &str {
    match value.find(separator) {
        Some(index) => &value[..index],
        None => value,
    }
}

fn after_userinfo(authority: &str) -> &str {
    match authority.rsplit_once(USERINFO_SEPARATOR) {
        Some((_, remainder)) => remainder,
        None => authority,
    }
}

fn split_host_and_port(host_and_port: &str, fallback: u16) -> Result<(&str, u16)> {
    match host_and_port.rsplit_once(PORT_SEPARATOR) {
        Some((host, port_text)) => {
            let port = port_text
                .parse::<u16>()
                .map_err(|_| Error::Validation { reason: MALFORMED_REMOTE_PORT.to_string() })?;
            if port < MIN_PORT {
                return Err(Error::Validation { reason: MALFORMED_REMOTE_PORT.to_string() });
            }
            Ok((host, port))
        }
        None => Ok((host_and_port, fallback)),
    }
}

fn validated_host(host: &str) -> Result<String> {
    if host.is_empty() || host.len() > MAX_HOST_LENGTH {
        return Err(Error::Validation { reason: MALFORMED_REMOTE_HOST.to_string() });
    }
    for label in host.split(HOST_LABEL_SEPARATOR) {
        let accepted = !label.is_empty()
            && label.len() <= MAX_HOST_LABEL_LENGTH
            && !label.starts_with(HOST_LABEL_HYPHEN)
            && !label.ends_with(HOST_LABEL_HYPHEN)
            && label
                .chars()
                .all(|value| value.is_ascii_alphanumeric() || value == HOST_LABEL_HYPHEN);
        if !accepted {
            return Err(Error::Validation { reason: MALFORMED_REMOTE_HOST.to_string() });
        }
    }
    Ok(host.to_ascii_lowercase())
}
