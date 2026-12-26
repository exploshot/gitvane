use std::cell::Cell;

use git2::{CertificateCheckStatus, Cred, CredentialType, ErrorClass, ErrorCode, Reference};
use shared_errors::{Error, PushRejection, TransportCause};

use crate::credentials::{
    AllowedCredentialKinds, CredentialRequest, GitCredential, RemoteIdentity, RemoteIntent,
    SecretBytes, after_userinfo,
};
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;

pub const MAX_CREDENTIAL_ATTEMPTS: usize = 8;

const SCHEME_SEPARATOR: &str = "://";
const REF_PREFIX: &str = "refs/";
const FORCE_REFSPEC_PREFIX: &str = "+";
const NEGATIVE_REFSPEC_PREFIX: &str = "^";
const REFSPEC_SEPARATOR: char = ':';
const SCP_SEPARATOR: char = ':';
const PATH_SEPARATOR: char = '/';
const LOGIN_SEPARATOR: char = '@';
const LOGIN_PUNCTUATION: [char; 3] = ['.', '_', '-'];
const OPTION_PREFIX: char = '-';
const SSH_URL_SCHEME: &str = "ssh";
const WINDOWS_PATH_SEPARATOR: char = '\\';
const REFSPEC_GLOB_SUFFIX: &str = "/*";
const REFSPEC_GLOB_PROBE_LEAF: &str = "probe";
const CONTROL_REPLACEMENT: char = ' ';
const EMPTY_PATH: &str = "";
const WINDOWS_DRIVE_AUTHORITY_LENGTH: usize = 1;
const ATTEMPT_INCREMENT: usize = 1;
const MAX_REFSPEC_LENGTH: usize = 1024;
const MAX_REMOTE_MESSAGE_LENGTH: usize = 512;
const MAX_REJECTED_REF_NAME_LENGTH: usize = 256;
const MAX_PUSH_REJECTIONS: usize = 64;
const AUTHORITY_TERMINATORS: [char; 7] = ['/', ' ', '\t', '\'', '"', ')', ','];

const INVALID_REFSPEC: &str = "refspec is not a well-formed git refspec";
const FETCH_DESTINATION_REFUSED: &str = "a fetch refspec destination must be under refs/";
const CREDENTIAL_KIND_NOT_ADVERTISED: &str =
    "credential kind was not advertised by the remote for this connection";
const ENDPOINT_MISMATCH: &str =
    "remote redirected authentication to an endpoint the credential is not scoped to";
const CERTIFICATE_HOST_REFUSED: &str = "remote certificate host is not the pinned endpoint";
const LOCAL_REMOTE_WITHOUT_TLS_PEER: &str =
    "a filesystem remote must not present a network certificate";
const CA_LOCATION_MARKER: &str = "could not configure per-connection certificate trust from ";
const SECRET_IS_NOT_UTF8: &str = "credential secret is not valid UTF-8";
const CREDENTIAL_CONSTRUCTION_FAILED: &str = "credential could not be constructed";
const DNS_FAILURE: [&str; 3] =
    ["could not resolve host", "name or service not known", "failed to resolve address"];
const UNREACHABLE: [&str; 3] =
    ["no route to host", "network is unreachable", "host is unreachable"];
const CONNECTION_REFUSED: &str = "connection refused";
const CONNECTION_TIMED_OUT: &str = "connection timed out";
const HOST_KEY_FAILURE: [&str; 2] =
    ["host key verification failed", "remote host identification has changed"];
const REPOSITORY_MISSING: [&str; 4] =
    ["repository not found", "requested url returned error: 404", "http 404", "status code: 404"];
const HTTP_UNAUTHORIZED: [&str; 3] =
    ["http 401", "status code: 401", "requested url returned error: 401"];
const HTTP_FORBIDDEN: [&str; 3] =
    ["http 403", "status code: 403", "requested url returned error: 403"];
const PROTOCOL_FAILURE: [&str; 3] = ["protocol error", "unsupported protocol", "broken pipe"];
const SOCKET_STALL: [&str; 2] =
    ["could not read from socket: timed out", "could not write to socket: timed out"];
const CONNECTION_CLOSED: [&str; 4] =
    ["broken pipe", "connection reset", "unexpected eof", "early eof"];
const HOST_PLACEHOLDER: &str = "<host>";

pub struct FirstSeen<T>(Cell<Option<T>>);

impl<T> Default for FirstSeen<T> {
    fn default() -> Self {
        Self(Cell::new(None))
    }
}

impl<T> FirstSeen<T> {
    pub fn record(&self, value: T) {
        if let Some(first) = self.0.take() {
            self.0.set(Some(first));
            return;
        }
        self.0.set(Some(value));
    }

    pub fn take(&self) -> Option<T> {
        self.0.take()
    }
}

impl<T: Clone> FirstSeen<T> {
    pub fn peek(&self) -> Option<T> {
        let first = self.0.take();
        self.0.set(first.clone());
        first
    }
}

#[derive(Default)]
pub struct CredentialAttempts(Cell<usize>);

impl CredentialAttempts {
    pub fn is_empty(&self) -> bool {
        self.0.get() == 0
    }

    pub fn record(&self, host: &str, username: Option<String>) -> Result<(), Error> {
        let used = self.0.get();
        if used >= MAX_CREDENTIAL_ATTEMPTS {
            return Err(Error::Authentication { host: host.to_string(), username });
        }
        self.0.set(used + ATTEMPT_INCREMENT);
        Ok(())
    }
}

pub fn matched_endpoint(endpoint: &RemoteIdentity, url: &str) -> Result<(), Error> {
    let observed = RemoteIdentity::parse(url)?;
    if &observed == endpoint {
        return Ok(());
    }
    Err(Error::Validation { reason: format!("{ENDPOINT_MISMATCH}: '{}'", observed.host()) })
}

pub fn certificate_pin(
    endpoint: Option<&RemoteIdentity>,
    failure: &FirstSeen<Error>,
    hostname: &str,
) -> Result<CertificateCheckStatus, git2::Error> {
    match pinned_certificate_host(endpoint, hostname) {
        Ok(()) => Ok(CertificateCheckStatus::CertificatePassthrough),
        Err(refusal) => {
            failure.record(refusal);
            Err(git2::Error::from_str(CERTIFICATE_HOST_REFUSED))
        }
    }
}

fn pinned_certificate_host(endpoint: Option<&RemoteIdentity>, hostname: &str) -> Result<(), Error> {
    let Some(endpoint) = endpoint else {
        return Err(Error::Validation { reason: LOCAL_REMOTE_WITHOUT_TLS_PEER.to_string() });
    };
    if endpoint.host().eq_ignore_ascii_case(hostname) {
        return Ok(());
    }
    Err(Error::Validation {
        reason: format!("{ENDPOINT_MISMATCH}: '{}'", sanitized_remote_message(hostname)),
    })
}

pub fn allowed_credential_kinds(allowed: CredentialType) -> AllowedCredentialKinds {
    AllowedCredentialKinds {
        default_helper: allowed.is_default(),
        username: allowed.is_username(),
        ssh_agent: allowed.is_ssh_key(),
        user_pass_plaintext: allowed.is_user_pass_plaintext(),
    }
}

pub fn credential_request(
    endpoint: &RemoteIdentity,
    url: &str,
    username_from_url: Option<&str>,
    allowed: CredentialType,
    intent: RemoteIntent,
) -> Result<CredentialRequest, Error> {
    let request = CredentialRequest::for_remote_url(
        url,
        username_from_url,
        allowed_credential_kinds(allowed),
        intent,
    )?;
    matched_endpoint(endpoint, url)?;
    Ok(request)
}

pub fn into_cred(
    allowed: AllowedCredentialKinds,
    credential: GitCredential,
) -> Result<Cred, Error> {
    match credential {
        GitCredential::DefaultHelper => {
            advertised_kind(allowed.default_helper)?;
            Cred::default().map_err(|_| credential_error())
        }
        GitCredential::Username { username } => {
            advertised_kind(allowed.username)?;
            Cred::username(&username).map_err(|_| credential_error())
        }
        GitCredential::SshAgent { username } => {
            advertised_kind(allowed.ssh_agent)?;
            Cred::ssh_key_from_agent(&username).map_err(|_| credential_error())
        }
        GitCredential::UserPassPlaintext { username, mut secret } => {
            advertised_kind(allowed.user_pass_plaintext)?;
            let text = secret_text(&mut secret)?;
            Cred::userpass_plaintext(&username, text).map_err(|_| credential_error())
        }
    }
}

pub fn classify_remote_error(
    endpoint: Option<&RemoteIdentity>,
    username: Option<String>,
    operation: &'static str,
    err: &git2::Error,
    url: &str,
) -> Error {
    let detail = scrubbed_detail(err.message(), url);
    if let Some(endpoint) = endpoint {
        let logged_detail = detail.replace(endpoint.host(), HOST_PLACEHOLDER);
        tracing::debug!(operation, detail = %logged_detail, "remote transport error");
    }
    if err.class() == ErrorClass::Ssl
        && err.code() == ErrorCode::Invalid
        && err.message().contains(CA_LOCATION_MARKER)
    {
        return Error::Git { operation, detail };
    }
    let Some(endpoint) = endpoint else {
        return Error::Git { operation, detail };
    };
    let host = endpoint.host().to_string();
    let lower = err.message().to_ascii_lowercase();
    let http_auth = err.class() == ErrorClass::Http
        && (HTTP_UNAUTHORIZED.iter().any(|marker| lower.contains(marker))
            || HTTP_FORBIDDEN.iter().any(|marker| lower.contains(marker)));
    if err.code() == ErrorCode::Auth || http_auth {
        return Error::Authentication { host, username };
    }
    match err.class() {
        ErrorClass::Net | ErrorClass::Ssl | ErrorClass::Ssh | ErrorClass::Http | ErrorClass::Os => {
            let cause = if DNS_FAILURE.iter().any(|marker| lower.contains(marker)) {
                TransportCause::Dns
            } else if UNREACHABLE.iter().any(|marker| lower.contains(marker)) {
                TransportCause::Unreachable
            } else if lower.contains(CONNECTION_REFUSED) {
                TransportCause::ConnectionRefused
            } else if lower.contains(CONNECTION_TIMED_OUT) {
                TransportCause::TimedOut
            } else if err.code() == ErrorCode::Timeout
                || SOCKET_STALL.iter().any(|marker| lower.contains(marker))
            {
                TransportCause::StalledTransfer
            } else if err.class() != ErrorClass::Ssh
                && CONNECTION_CLOSED.iter().any(|marker| lower.contains(marker))
            {
                TransportCause::ConnectionClosed
            } else if HOST_KEY_FAILURE.iter().any(|marker| lower.contains(marker)) {
                TransportCause::HostKey
            } else if (err.class() == ErrorClass::Http && err.code() == ErrorCode::NotFound)
                || REPOSITORY_MISSING.iter().any(|marker| lower.contains(marker))
            {
                TransportCause::RepositoryNotFound
            } else if err.code() == ErrorCode::Eof
                || PROTOCOL_FAILURE.iter().any(|marker| lower.contains(marker))
                || matches!(err.class(), ErrorClass::Http | ErrorClass::Ssl | ErrorClass::Ssh)
            {
                TransportCause::Protocol
            } else {
                TransportCause::Other
            };
            Error::Transport { host, username, cause }
        }
        _ => Error::Git { operation, detail },
    }
}

pub fn scrubbed_detail(message: &str, url: &str) -> String {
    let sanitized_url = url_without_userinfo(url);
    let replaced = if sanitized_url == url {
        message.to_string()
    } else {
        message.replace(url, &sanitized_url)
    };
    sanitized_remote_message(&scrub_userinfo(&replaced))
}

pub fn scrub_userinfo(text: &str) -> String {
    let mut scrubbed = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let Some(index) = rest.find(SCHEME_SEPARATOR) else {
            scrubbed.push_str(rest);
            return scrubbed;
        };
        let boundary = index + SCHEME_SEPARATOR.len();
        scrubbed.push_str(&rest[..boundary]);
        let remainder = &rest[boundary..];
        let (authority, tail) = match remainder.find(&AUTHORITY_TERMINATORS[..]) {
            Some(position) => remainder.split_at(position),
            None => (remainder, EMPTY_PATH),
        };
        scrubbed.push_str(after_userinfo(authority));
        rest = tail;
    }
}

pub fn remote_login(url: &str) -> Option<&str> {
    let authority = match url.split_once(SCHEME_SEPARATOR) {
        Some((_, remainder)) => remainder.split(PATH_SEPARATOR).next(),
        None if is_scp_like_remote_url(url) => url.split(SCP_SEPARATOR).next(),
        None => None,
    };
    authority?.rsplit_once(LOGIN_SEPARATOR).map(|(login, _)| login)
}

pub(crate) fn url_with_plain_ssh_login(url: &str) -> bool {
    let authority = match url.split_once(SCHEME_SEPARATOR) {
        Some((scheme, remainder)) if scheme.eq_ignore_ascii_case(SSH_URL_SCHEME) => {
            remainder.split(PATH_SEPARATOR).next()
        }
        Some(_) => None,
        None if is_scp_like_remote_url(url) => url.split(SCP_SEPARATOR).next(),
        None => None,
    };
    authority.and_then(|authority| authority.split_once(LOGIN_SEPARATOR)).is_some_and(
        |(login, host)| {
            !login.is_empty()
                && !login.starts_with(OPTION_PREFIX)
                && login.chars().all(|letter| {
                    letter.is_ascii_alphanumeric() || LOGIN_PUNCTUATION.contains(&letter)
                })
                && !host.starts_with(OPTION_PREFIX)
                && !host.contains(LOGIN_SEPARATOR)
        },
    )
}

pub(crate) fn url_carries_credentials(url: &str) -> bool {
    match url.split_once(SCHEME_SEPARATOR) {
        Some((scheme, remainder)) => remainder
            .split(PATH_SEPARATOR)
            .next()
            .and_then(|authority| authority.rsplit_once(LOGIN_SEPARATOR))
            .is_some_and(|(login, _)| {
                !scheme.eq_ignore_ascii_case(SSH_URL_SCHEME) || login.contains(SCP_SEPARATOR)
            }),
        None => scp_hides_password(url),
    }
}

pub(crate) fn scp_hides_password(url: &str) -> bool {
    is_scp_like_remote_url(url)
        && url
            .split_once(SCP_SEPARATOR)
            .and_then(|(_, path)| path.rsplit_once(LOGIN_SEPARATOR))
            .is_some_and(|(_, host)| host.contains(SCP_SEPARATOR))
}

pub(crate) fn displayed_url(url: &str) -> String {
    if url_with_plain_ssh_login(url) && !scp_hides_password(url) {
        url.to_owned()
    } else {
        url_without_userinfo(url)
    }
}

pub fn url_without_userinfo(url: &str) -> String {
    match url.split_once(SCHEME_SEPARATOR) {
        Some((scheme, remainder)) => {
            let (authority, path) = match remainder.find(PATH_SEPARATOR) {
                Some(index) => remainder.split_at(index),
                None => (remainder, EMPTY_PATH),
            };
            format!("{scheme}{SCHEME_SEPARATOR}{}{path}", after_userinfo(authority))
        }
        None => match url.split_once(SCP_SEPARATOR) {
            Some((authority, path)) if is_scp_like_remote_url(url) => {
                format!("{}{SCP_SEPARATOR}{path}", after_userinfo(authority))
            }
            _ => url.to_string(),
        },
    }
}

pub fn is_scp_like_remote_url(url: &str) -> bool {
    if url.contains(SCHEME_SEPARATOR) {
        return false;
    }
    let Some((authority, path)) = url.split_once(SCP_SEPARATOR) else {
        return false;
    };
    if authority.is_empty() || path.is_empty() {
        return false;
    }
    if authority.contains(PATH_SEPARATOR)
        || cfg!(windows) && authority.contains(WINDOWS_PATH_SEPARATOR)
    {
        return false;
    }
    !is_windows_drive_authority(authority)
}

pub fn sanitized_remote_message(message: &str) -> String {
    message
        .chars()
        .take(MAX_REMOTE_MESSAGE_LENGTH)
        .map(|value| if value.is_control() { CONTROL_REPLACEMENT } else { value })
        .collect()
}

pub fn sanitized_rejected_ref_name(reported: &str) -> String {
    reported
        .chars()
        .take(MAX_REJECTED_REF_NAME_LENGTH)
        .map(|value| if value.is_control() { CONTROL_REPLACEMENT } else { value })
        .collect()
}

pub fn bounded_push_rejections(rejections: Vec<PushRejection>) -> Vec<PushRejection> {
    rejections.into_iter().take(MAX_PUSH_REJECTIONS).collect()
}

pub fn validated_fetch_refspec(refspec: &str) -> Result<String, Error> {
    if let Some(source) = refspec.strip_prefix(NEGATIVE_REFSPEC_PREFIX) {
        refspec_body(refspec)?;
        if source.contains(REFSPEC_SEPARATOR) || source.starts_with(FORCE_REFSPEC_PREFIX) {
            return Err(refspec_error(refspec));
        }
        validated_refspec_side(source, refspec)?;
        return Ok(refspec.to_owned());
    }
    let body = refspec_body(refspec)?;
    let Some((source, destination)) = body.split_once(REFSPEC_SEPARATOR) else {
        validated_refspec_side(body, refspec)?;
        return Ok(refspec.to_owned());
    };
    validated_refspec_side(source, refspec)?;
    if !destination.starts_with(REF_PREFIX) {
        return Err(fetch_destination_error(refspec));
    }
    validated_refspec_side(destination, refspec)?;
    Ok(refspec.to_string())
}

pub fn validated_push_refspec(refspec: &str) -> Result<String, Error> {
    let body = refspec_body(refspec)?;
    match body.split_once(REFSPEC_SEPARATOR) {
        Some((source, destination)) => {
            if source.is_empty() {
                if refspec.starts_with(FORCE_REFSPEC_PREFIX)
                    || !destination.starts_with(LOCAL_BRANCH_REF_PREFIX)
                    || !Reference::is_valid_name(destination)
                {
                    return Err(refspec_error(refspec));
                }
                return Ok(refspec.to_string());
            }
            if !crate::validation::is_full_oid_hex(source) {
                validated_refspec_side(source, refspec)?;
            }
            validated_refspec_side(destination, refspec)?;
        }
        None => validated_refspec_side(body, refspec)?,
    }
    Ok(refspec.to_string())
}

fn refspec_body(refspec: &str) -> Result<&str, Error> {
    if refspec.is_empty()
        || refspec.len() > MAX_REFSPEC_LENGTH
        || refspec.as_bytes().contains(&0)
        || refspec.chars().any(char::is_control)
    {
        return Err(refspec_error(refspec));
    }
    match refspec.strip_prefix(FORCE_REFSPEC_PREFIX) {
        Some(unforced) => Ok(unforced),
        None => Ok(refspec),
    }
}

fn validated_refspec_side(side: &str, refspec: &str) -> Result<(), Error> {
    let candidate = match side.strip_suffix(REFSPEC_GLOB_SUFFIX) {
        Some(prefix) => format!("{prefix}{PATH_SEPARATOR}{REFSPEC_GLOB_PROBE_LEAF}"),
        None => side.to_string(),
    };
    if candidate.is_empty()
        || candidate.as_bytes().contains(&0)
        || !Reference::is_valid_name(&candidate)
    {
        return Err(refspec_error(refspec));
    }
    Ok(())
}

fn refspec_error(refspec: &str) -> Error {
    Error::Validation {
        reason: format!("{INVALID_REFSPEC}: '{}'", sanitized_remote_message(refspec)),
    }
}

fn fetch_destination_error(refspec: &str) -> Error {
    Error::Validation {
        reason: format!("{FETCH_DESTINATION_REFUSED}: '{}'", sanitized_remote_message(refspec)),
    }
}

fn is_windows_drive_authority(authority: &str) -> bool {
    cfg!(windows)
        && authority.len() == WINDOWS_DRIVE_AUTHORITY_LENGTH
        && authority.chars().all(|value| value.is_ascii_alphabetic())
}

fn advertised_kind(allowed: bool) -> Result<(), Error> {
    if allowed {
        return Ok(());
    }
    Err(Error::Validation { reason: CREDENTIAL_KIND_NOT_ADVERTISED.to_string() })
}

fn secret_text(secret: &mut SecretBytes) -> Result<&str, Error> {
    std::str::from_utf8(secret.as_bytes())
        .map_err(|_| Error::Validation { reason: SECRET_IS_NOT_UTF8.to_string() })
}

fn credential_error() -> Error {
    Error::Validation { reason: CREDENTIAL_CONSTRUCTION_FAILED.to_string() }
}
