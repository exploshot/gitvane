#[path = "../src/credentials.rs"]
mod credentials;

use credentials::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential, RemoteIdentity,
    RemoteIntent, RemoteScheme, RepositoryCredentials,
};
use shared_errors::{Error, Result};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

struct CheckingCredentialSource;

impl CredentialSource for CheckingCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        assert_eq!(request.remote().scheme(), RemoteScheme::Ssh);
        assert_eq!(request.remote().host(), "git.example.test");
        assert_eq!(request.remote().port(), 2222);
        assert_eq!(request.url(), "ssh://git@git.example.test:2222/repository.git");
        assert_eq!(request.username_from_url(), Some("git"));
        assert_eq!(request.intent(), RemoteIntent::Push);
        assert!(!request.allowed().default_helper);
        assert!(!request.allowed().username);
        assert!(request.allowed().ssh_agent);
        assert!(!request.allowed().ssh_key);
        assert!(!request.allowed().user_pass_plaintext);
        Ok(GitCredential::SshAgent { username: "git".into() })
    }
}

#[test]
fn sibling_consumer_constructs_request_and_calls_source() -> Result<()> {
    let request = CredentialRequest::for_remote_url(
        "ssh://git@git.example.test:2222/repository.git",
        Some("git"),
        AllowedCredentialKinds {
            default_helper: false,
            username: false,
            ssh_agent: true,
            ssh_key: false,
            user_pass_plaintext: false,
        },
        RemoteIntent::Push,
    )?;
    let source: &dyn CredentialSource = &CheckingCredentialSource;
    let credential = source.credential(&request)?;
    source.authenticated();
    assert!(matches!(credential, GitCredential::SshAgent { username } if username == "git"));
    Ok(())
}

#[test]
fn request_preserves_absent_username_and_https_fetch() {
    let request = CredentialRequest::new(
        RemoteIdentity::new(RemoteScheme::Https, "example.test".into(), 443),
        "https://example.test/repository.git".to_owned(),
        None,
        AllowedCredentialKinds {
            default_helper: true,
            username: true,
            ssh_agent: false,
            ssh_key: true,
            user_pass_plaintext: true,
        },
        RemoteIntent::Fetch,
    );
    assert_eq!(request.remote().scheme(), RemoteScheme::Https);
    assert_eq!(request.remote().host(), "example.test");
    assert_eq!(request.remote().port(), 443);
    assert_eq!(request.username_from_url(), None);
    assert_eq!(request.intent(), RemoteIntent::Fetch);
    assert!(request.allowed().default_helper);
    assert!(request.allowed().username);
    assert!(!request.allowed().ssh_agent);
    assert!(request.allowed().ssh_key);
    assert!(request.allowed().user_pass_plaintext);
}

#[test]
fn sibling_consumer_can_read_all_credential_variants() {
    assert!(matches!(GitCredential::DefaultHelper, GitCredential::DefaultHelper));
    let username_only = GitCredential::Username { username: SSH_USERNAME.into() };
    match username_only {
        GitCredential::Username { username } => assert_eq!(username, SSH_USERNAME),
        _ => panic!("expected a username advertisement"),
    }
    let key = GitCredential::SshKey {
        username: "git".into(),
        public_key: Some("key.pub".into()),
        private_key: "key".into(),
        passphrase: Some(b"passphrase".to_vec().into()),
    };
    match key {
        GitCredential::SshKey { username, public_key, private_key, passphrase } => {
            assert_eq!(username, "git");
            assert_eq!(public_key, Some("key.pub".into()));
            assert_eq!(private_key, std::path::PathBuf::from("key"));
            assert_eq!(passphrase.expect("passphrase").as_bytes(), b"passphrase");
        }
        _ => panic!("expected SSH key"),
    }
    let password = GitCredential::UserPassPlaintext {
        username: "user".into(),
        secret: b"password".to_vec().into(),
    };
    match password {
        GitCredential::UserPassPlaintext { username, mut secret } => {
            assert_eq!(username, "user");
            assert_eq!(secret.as_bytes(), b"password");
        }
        _ => panic!("expected plaintext credential"),
    }
}

struct RecordedRequest {
    host: String,
    port: u16,
    username: Option<String>,
    intent: RemoteIntent,
}

struct RecordingCredentialSource {
    seen: std::sync::Mutex<Vec<RecordedRequest>>,
}

impl CredentialSource for RecordingCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        self.seen.lock().expect("recorder").push(RecordedRequest {
            host: request.remote().host().to_string(),
            port: request.remote().port(),
            username: request.username_from_url().map(str::to_string),
            intent: request.intent(),
        });
        Ok(GitCredential::SshAgent {
            username: request.username_from_url().unwrap_or(SSH_USERNAME).to_string(),
        })
    }
}

const SSH_USERNAME: &str = "git";
const SCP_URL: &str = "git@Git.Example.Test:org/repo.git";
const SCP_HOST: &str = "git.example.test";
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
const UNSUPPORTED_SCHEME_REASON: &str =
    "remote URL scheme is not supported; use an https://, ssh:// or scp-style remote";
const MALFORMED_HOST_REASON: &str = "remote URL host is malformed";
const MALFORMED_PORT_REASON: &str = "remote URL port is out of range";
const IPV6_HOST_REASON: &str =
    "remote URL host is an IPv6 literal, which is not supported; use a hostname";
const SUPPORTED_SCHEMES: [RemoteScheme; 2] = [RemoteScheme::Https, RemoteScheme::Ssh];
const REFUSAL_REASONS: [&str; 4] =
    [UNSUPPORTED_SCHEME_REASON, MALFORMED_HOST_REASON, MALFORMED_PORT_REASON, IPV6_HOST_REASON];
const SINGLE_RECORDED_REQUEST: usize = 1;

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
fn parse_normalises_an_scp_style_remote_to_ssh() -> Result<()> {
    let identity = RemoteIdentity::parse(SCP_URL)?;
    assert_eq!(identity.scheme(), RemoteScheme::Ssh);
    assert_eq!(identity.host(), SCP_HOST);
    assert_eq!(identity.port(), SSH_DEFAULT_PORT);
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

#[test]
fn a_recording_source_observes_the_request_built_from_a_parsed_url() -> Result<()> {
    let identity = RemoteIdentity::parse(SSH_URL)?;
    let request = CredentialRequest::new(
        identity,
        SSH_URL.to_owned(),
        Some(SSH_USERNAME.to_string()),
        AllowedCredentialKinds {
            default_helper: false,
            username: false,
            ssh_agent: true,
            ssh_key: true,
            user_pass_plaintext: false,
        },
        RemoteIntent::Fetch,
    );
    let source = RecordingCredentialSource { seen: std::sync::Mutex::new(Vec::new()) };
    let credential = source.credential(&request)?;
    assert!(matches!(credential, GitCredential::SshAgent { username } if username == SSH_USERNAME));
    let seen = source.seen.lock().expect("recorder");
    assert_eq!(seen.len(), SINGLE_RECORDED_REQUEST);
    let recorded = seen.first().expect("recorded request");
    assert_eq!(recorded.host.as_str(), SSH_HOST);
    assert_eq!(recorded.port, SSH_PORT);
    assert_eq!(recorded.username.as_deref(), Some(SSH_USERNAME));
    assert_eq!(recorded.intent, RemoteIntent::Fetch);
    Ok(())
}

struct RecordingRepositoryCredentials {
    repositories: Mutex<Vec<PathBuf>>,
}

impl RepositoryCredentials for RecordingRepositoryCredentials {
    fn for_repository(&self, repository: &Path) -> Arc<dyn CredentialSource> {
        self.repositories.lock().unwrap().push(repository.to_path_buf());
        Arc::new(CheckingCredentialSource)
    }
}

#[test]
fn a_repository_factory_hands_out_a_source_whose_default_settlement_hooks_are_inert() {
    let factory = RecordingRepositoryCredentials { repositories: Mutex::new(Vec::new()) };
    let repository = Path::new("/repositories/contract");
    let source = factory.for_repository(repository);
    source.rejected();
    assert_eq!(source.take_warning(), None);
    assert_eq!(*factory.repositories.lock().unwrap(), vec![repository.to_path_buf()]);
}
