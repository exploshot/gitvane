use crate::credentials;

use credentials::{RemoteIdentity, RemoteScheme};
use shared_errors::{Error, Result};

const HTTPS_URL: &str = "https://example.test/org/repo.git";
const HTTPS_HOST: &str = "example.test";
const HTTPS_PORT: u16 = 443;
const HTTPS_EXPLICIT_URL: &str = "https://user@Example.Test:8443/org/repo.git";
const HTTPS_EXPLICIT_PORT: u16 = 8443;
const SSH_URL: &str = "ssh://git@git.example.test:2222/org/repo.git";
const SSH_HOST: &str = "git.example.test";
const SSH_PORT: u16 = 2222;
const SSH_DEFAULT_PORT: u16 = 22;
const SSH_DEFAULT_URL: &str = "ssh://git.example.test/org/repo.git";
const UNSUPPORTED_SCHEME_URL: &str = "ftp://example.test/org/repo.git";
const PATHLESS_URL: &str = "/var/lib/repositories/repo.git";
const EMPTY_HOST_URL: &str = "https:///org/repo.git";
const MALFORMED_HOST_URL: &str = "https://exa_mple.test/org/repo.git";
const HYPHEN_HOST_URL: &str = "https://-example.test/org/repo.git";
const OUT_OF_RANGE_PORT_URL: &str = "https://example.test:99999/org/repo.git";
const ZERO_PORT_URL: &str = "https://example.test:0/org/repo.git";
const IPV6_URL: &str = "https://[2001:db8::1]/org/repo.git";
const IPV6_PORT_URL: &str = "https://[2001:db8::1]:8443/org/repo.git";
const IPV6_SCP_URL: &str = "[2001:db8::1]:org/repo.git";
const SCP_BRACKETED_PATH_URL: &str = "git@git.example.test:repos/[wip]/tool.git";
const SCP_BRACKETED_PATH_HOST: &str = "git.example.test";
const BACKSLASH_SMUGGLED_HOST_URL: &str = "https://evil.example\\@github.com/o/r.git";
const BACKSLASH_SMUGGLED_HOST_PORT_URL: &str = "https://evil.example:9443\\@github.com/o/r.git";
const WHITESPACE_SMUGGLED_HOST_URL: &str = "https://evil.example @github.com/o/r.git";
const QUERY_SMUGGLED_HOST_URL: &str = "https://evil.example?@github.com/o/r.git";
const FRAGMENT_SMUGGLED_HOST_URL: &str = "https://evil.example#@github.com/o/r.git";
const SCP_HOST_WITH_WINDOWS_STYLE_PATH: &str = "git@git.example.test:C:\\tool.git";
const SCP_HOST_WITH_WINDOWS_STYLE_PATH_HOST: &str = "git.example.test";
const UNSUPPORTED_SCHEME_REASON: &str =
    "remote URL scheme is not supported; use an https://, ssh:// or scp-style remote";
const MALFORMED_HOST_REASON: &str = "remote URL host is malformed";
const MALFORMED_PORT_REASON: &str = "remote URL port is out of range";
const IPV6_HOST_REASON: &str =
    "remote URL host is an IPv6 literal, which is not supported; use a hostname";
const AMBIGUOUS_AUTHORITY_REASON: &str =
    "remote URL authority must not contain a backslash, ?, # or a space";
const SUPPORTED_SCHEMES: [RemoteScheme; 2] = [RemoteScheme::Https, RemoteScheme::Ssh];
const REFUSAL_REASONS: [&str; 4] =
    [UNSUPPORTED_SCHEME_REASON, MALFORMED_HOST_REASON, MALFORMED_PORT_REASON, IPV6_HOST_REASON];

#[test]
fn parse_accepts_one_url_per_supported_scheme() -> Result<()> {
    let accepted = vec![
        (RemoteIdentity::parse(HTTPS_URL)?, RemoteScheme::Https, HTTPS_HOST, HTTPS_PORT),
        (
            RemoteIdentity::parse(HTTPS_EXPLICIT_URL)?,
            RemoteScheme::Https,
            HTTPS_HOST,
            HTTPS_EXPLICIT_PORT,
        ),
        (RemoteIdentity::parse(SSH_URL)?, RemoteScheme::Ssh, SSH_HOST, SSH_PORT),
        (RemoteIdentity::parse(SSH_DEFAULT_URL)?, RemoteScheme::Ssh, SSH_HOST, SSH_DEFAULT_PORT),
    ];
    assert!(!accepted.is_empty());
    assert!(accepted.len() >= SUPPORTED_SCHEMES.len());
    for supported in SUPPORTED_SCHEMES {
        assert!(
            accepted.iter().any(|(_, scheme, _, _)| *scheme == supported),
            "no accepted URL covers {supported:?}"
        );
    }
    for (identity, scheme, host, port) in &accepted {
        assert_eq!(identity.scheme(), *scheme);
        assert_eq!(identity.host(), *host);
        assert_eq!(identity.port(), *port);
    }
    Ok(())
}

#[test]
fn parse_accepts_an_scp_style_remote_whose_path_contains_brackets() -> Result<()> {
    let identity = RemoteIdentity::parse(SCP_BRACKETED_PATH_URL)?;
    assert_eq!(identity.scheme(), RemoteScheme::Ssh);
    assert_eq!(identity.host(), SCP_BRACKETED_PATH_HOST);
    assert_eq!(identity.port(), SSH_DEFAULT_PORT);
    Ok(())
}

#[test]
fn parse_rejects_an_authority_other_parsers_read_as_a_different_host() {
    let rejected = [
        BACKSLASH_SMUGGLED_HOST_URL,
        BACKSLASH_SMUGGLED_HOST_PORT_URL,
        WHITESPACE_SMUGGLED_HOST_URL,
        QUERY_SMUGGLED_HOST_URL,
        FRAGMENT_SMUGGLED_HOST_URL,
    ];
    for url in rejected {
        match RemoteIdentity::parse(url) {
            Err(Error::Validation { reason }) => assert_eq!(reason, AMBIGUOUS_AUTHORITY_REASON),
            Err(other) => panic!("expected an authority refusal for {url}, got {other}"),
            Ok(identity) => {
                panic!("expected {url} to be rejected, parsed host '{}'", identity.host())
            }
        }
    }
}

#[test]
fn parse_still_accepts_an_scp_style_remote_whose_path_is_a_windows_drive_path() -> Result<()> {
    let identity = RemoteIdentity::parse(SCP_HOST_WITH_WINDOWS_STYLE_PATH)?;
    assert_eq!(identity.scheme(), RemoteScheme::Ssh);
    assert_eq!(identity.host(), SCP_HOST_WITH_WINDOWS_STYLE_PATH_HOST);
    assert_eq!(identity.port(), SSH_DEFAULT_PORT);
    Ok(())
}

#[test]
fn parse_rejects_unsupported_schemes_ipv6_literals_malformed_hosts_and_bad_ports() {
    let rejected = vec![
        (UNSUPPORTED_SCHEME_URL, UNSUPPORTED_SCHEME_REASON),
        (PATHLESS_URL, UNSUPPORTED_SCHEME_REASON),
        (EMPTY_HOST_URL, MALFORMED_HOST_REASON),
        (MALFORMED_HOST_URL, MALFORMED_HOST_REASON),
        (HYPHEN_HOST_URL, MALFORMED_HOST_REASON),
        (OUT_OF_RANGE_PORT_URL, MALFORMED_PORT_REASON),
        (IPV6_URL, IPV6_HOST_REASON),
        (IPV6_PORT_URL, IPV6_HOST_REASON),
        (IPV6_SCP_URL, IPV6_HOST_REASON),
    ];
    assert!(!rejected.is_empty());
    assert!(rejected.len() >= REFUSAL_REASONS.len());
    for reason in REFUSAL_REASONS {
        assert!(
            rejected.iter().any(|(_, expected)| *expected == reason),
            "no rejected URL produces '{reason}'"
        );
    }
    for &(url, expected) in &rejected {
        match RemoteIdentity::parse(url) {
            Err(Error::Validation { reason }) => assert_eq!(reason, expected),
            Err(other) => panic!("expected a validation refusal for {url}, got {other}"),
            Ok(_) => panic!("expected {url} to be rejected"),
        }
    }
    match RemoteIdentity::parse(ZERO_PORT_URL) {
        Err(Error::Validation { reason }) => assert_eq!(reason, MALFORMED_PORT_REASON),
        Err(other) => panic!("expected a validation refusal for a zero port, got {other}"),
        Ok(_) => panic!("expected a zero port to be rejected"),
    }
}
