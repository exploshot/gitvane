use std::net::Ipv6Addr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use shared_errors::{AccessRefusal, Error, Result};
use shared_types::automatic_fetch::AutomaticFetchChoice;

const ERASED_SECRET_BYTE: u8 = 0;
pub(crate) const SCHEME_SEPARATOR: &str = "://";
const HTTP_PREFIX: &str = "http://";
const HTTPS_SCHEME: &str = "https";
pub(crate) const SSH_SCHEME: &str = "ssh";
const HTTP_DEFAULT_PORT: u16 = 80;
const HTTPS_DEFAULT_PORT: u16 = 443;
const SSH_DEFAULT_PORT: u16 = 22;
pub(crate) const USERINFO_SEPARATOR: char = '@';
pub(crate) const PORT_SEPARATOR: char = ':';
const PATH_SEPARATOR: char = '/';
const HOST_LABEL_SEPARATOR: char = '.';
const HOST_LABEL_HYPHEN: char = '-';
pub(crate) const IPV6_LITERAL_OPEN: char = '[';
pub(crate) const IPV6_LITERAL_CLOSE: char = ']';
const MIN_PORT: u16 = 1;
const MAX_HOST_LENGTH: usize = 253;
const MAX_HOST_LABEL_LENGTH: usize = 63;
const MALFORMED_REMOTE_URL: &str =
    "remote URL must not be empty or contain NUL or control characters";
const AMBIGUOUS_REMOTE_AUTHORITY: &str =
    "remote URL authority must not contain a backslash, ?, # or a space";
const AMBIGUOUS_AUTHORITY_CHARACTERS: [char; 4] = ['\\', '?', '#', ' '];
pub const UNSUPPORTED_REMOTE_SCHEME: &str =
    "remote URL scheme is not supported; use an https://, ssh:// or scp-style remote";
const MALFORMED_REMOTE_HOST: &str = "remote URL host is malformed";
const IPV6_STAND_IN: &str = "localhost";
const UNSUPPORTED_IPV6_HOST: &str =
    "remote URL host is an IPv6 literal, which is not supported; use a hostname";
const MALFORMED_REMOTE_PORT: &str = "remote URL port is out of range";
const SSH_AGENT_UNAVAILABLE: &str = "the SSH agent cannot be reached; start it, then retry";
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

const BASIC_AUTH_SCHEME: &str = "Basic ";
const BASIC_AUTH_SEPARATOR: u8 = b':';
const NON_HTTPS_CREDENTIAL: &str =
    "only a username and password credential carries an authorization header";

pub struct SecretHeader(Vec<u8>);

impl SecretHeader {
    pub fn as_ascii(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for SecretHeader {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SecretHeader(<redacted>)")
    }
}

impl Drop for SecretHeader {
    fn drop(&mut self) {
        self.0.fill(ERASED_SECRET_BYTE);
        std::hint::black_box(&mut self.0);
    }
}

impl GitCredential {
    pub fn basic_authorization(&self) -> Result<SecretHeader> {
        let GitCredential::UserPassPlaintext { username, secret } = self else {
            return Err(Error::Validation { reason: NON_HTTPS_CREDENTIAL.to_owned() });
        };
        let mut plain = Vec::with_capacity(username.len() + 1 + secret.0.len());
        plain.extend_from_slice(username.as_bytes());
        plain.push(BASIC_AUTH_SEPARATOR);
        let mut secret_copy = secret.clone();
        plain.extend_from_slice(secret_copy.as_bytes());
        let mut encoded: SecretBytes = BASE64_STANDARD.encode(&plain).into_bytes().into();
        plain.fill(ERASED_SECRET_BYTE);
        let mut header = BASIC_AUTH_SCHEME.as_bytes().to_vec();
        header.extend_from_slice(encoded.as_bytes());
        Ok(SecretHeader(header))
    }
}

pub enum SshTransport {
    UserConfig,
    Agent { socket: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteScheme {
    Http,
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
                let authority = up_to(remainder, PATH_SEPARATOR);
                if authority.contains(AMBIGUOUS_AUTHORITY_CHARACTERS) {
                    return Err(Error::Validation {
                        reason: AMBIGUOUS_REMOTE_AUTHORITY.to_string(),
                    });
                }
                let authority = without_ipv6_literal(authority)?;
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

    pub(crate) fn of_ssh_remote(url: &str) -> Result<Self> {
        let Some((literal, address)) = ipv6_host(url) else { return Self::parse(url) };
        let named = Self::parse(&url.replacen(&literal, IPV6_STAND_IN, 1))?;
        if named.scheme != RemoteScheme::Ssh {
            return Self::parse(url);
        }
        Ok(Self { host: address.to_string(), ..named })
    }

    fn of_lfs_server(url: &str) -> Result<Self> {
        let Some(address) = url.strip_prefix(HTTP_PREFIX) else {
            return Self::parse(url);
        };
        let secure = Self::parse(&format!("{HTTPS_SCHEME}{SCHEME_SEPARATOR}{address}"))?;
        let authority = after_userinfo(up_to(address, PATH_SEPARATOR));
        let (_, port) = split_host_and_port(authority, default_port(RemoteScheme::Http))?;
        Ok(Self::new(RemoteScheme::Http, secure.host, port))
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

    pub fn for_lfs_server(
        url: &str,
        username_from_url: Option<&str>,
        allowed: AllowedCredentialKinds,
    ) -> Result<Self> {
        let remote = RemoteIdentity::of_lfs_server(url)?;
        let username = username_from_url.map(str::to_owned);
        Ok(Self::new(remote, url.to_owned(), username, allowed, RemoteIntent::Fetch))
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
    fn unattended(&self) -> bool {
        false
    }

    fn automatic_fetch_choice(&self, _remote_name: &str) -> Option<AutomaticFetchChoice> {
        None
    }

    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential>;

    fn stored_credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        self.credential(request)
    }

    fn credential_after_refusal(
        &self,
        _request: &CredentialRequest,
        _refusal: AccessRefusal,
    ) -> Result<Option<GitCredential>> {
        Ok(None)
    }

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

pub struct MissingCredentialSource;

impl CredentialSource for MissingCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_owned(),
            username: request.username_from_url().map(str::to_owned),
        })
    }
}

pub trait RepositoryCredentials: Send + Sync {
    fn for_repository(
        &self,
        repository: &Path,
        cancelled: Arc<AtomicBool>,
    ) -> Arc<dyn CredentialSource>;
}

fn scheme_from_name(name: &str) -> Result<RemoteScheme> {
    match name {
        HTTPS_SCHEME => Ok(RemoteScheme::Https),
        SSH_SCHEME => Ok(RemoteScheme::Ssh),
        _ => Err(Error::Validation { reason: UNSUPPORTED_REMOTE_SCHEME.to_string() }),
    }
}

pub(crate) fn split_scp_address(url: &str) -> Option<(&str, &str)> {
    let (login, path) = url.split_once(PORT_SEPARATOR)?;
    if !login.contains(IPV6_LITERAL_OPEN) {
        return Some((login, path));
    }
    let end = url.find(IPV6_LITERAL_CLOSE)? + IPV6_LITERAL_CLOSE.len_utf8();
    Some((&url[..end], url[end..].strip_prefix(PORT_SEPARATOR)?))
}

fn ipv6_host(url: &str) -> Option<(String, Ipv6Addr)> {
    let login = match url.split_once(SCHEME_SEPARATOR) {
        Some((_, remainder)) => up_to(remainder, PATH_SEPARATOR),
        None => split_scp_address(url)?.0,
    };
    let host = after_userinfo(login).strip_prefix(IPV6_LITERAL_OPEN)?;
    let (address, port) = host.split_once(IPV6_LITERAL_CLOSE)?;
    if !port.is_empty() && !port.starts_with(PORT_SEPARATOR) {
        return None;
    }
    let literal = format!("{IPV6_LITERAL_OPEN}{address}{IPV6_LITERAL_CLOSE}");
    Some((literal, address.parse().ok()?))
}

fn without_ipv6_literal(authority: &str) -> Result<&str> {
    if authority.contains(IPV6_LITERAL_OPEN) || authority.contains(IPV6_LITERAL_CLOSE) {
        return Err(Error::Validation { reason: UNSUPPORTED_IPV6_HOST.to_string() });
    }
    Ok(authority)
}

fn default_port(scheme: RemoteScheme) -> u16 {
    match scheme {
        RemoteScheme::Http => HTTP_DEFAULT_PORT,
        RemoteScheme::Https => HTTPS_DEFAULT_PORT,
        RemoteScheme::Ssh => SSH_DEFAULT_PORT,
    }
}

pub(crate) fn up_to(value: &str, separator: char) -> &str {
    match value.find(separator) {
        Some(index) => &value[..index],
        None => value,
    }
}

pub(crate) fn after_userinfo(authority: &str) -> &str {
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

#[cfg(test)]
#[path = "../tests/unit/credentials.rs"]
mod credentials_tests;
