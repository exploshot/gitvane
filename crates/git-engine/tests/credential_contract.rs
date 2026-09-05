#[path = "../src/credentials.rs"]
mod credentials;

use credentials::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential, RemoteIdentity,
    RemoteIntent, RemoteScheme,
};
use shared_errors::Result;

struct CheckingCredentialSource;

impl CredentialSource for CheckingCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        assert_eq!(request.remote().scheme(), RemoteScheme::Ssh);
        assert_eq!(request.remote().host(), "git.example.test");
        assert_eq!(request.remote().port(), 2222);
        assert_eq!(request.username_from_url(), Some("git"));
        assert_eq!(request.intent(), RemoteIntent::Push);
        assert!(!request.allowed().default_helper);
        assert!(request.allowed().ssh_agent);
        assert!(!request.allowed().ssh_key);
        assert!(!request.allowed().user_pass_plaintext);
        Ok(GitCredential::SshAgent { username: "git".into() })
    }
}

#[test]
fn sibling_consumer_constructs_request_and_calls_source() -> Result<()> {
    let request = CredentialRequest::new(
        RemoteIdentity::new(RemoteScheme::Ssh, "git.example.test".into(), 2222),
        Some("git".into()),
        AllowedCredentialKinds {
            default_helper: false,
            ssh_agent: true,
            ssh_key: false,
            user_pass_plaintext: false,
        },
        RemoteIntent::Push,
    );
    let source: &dyn CredentialSource = &CheckingCredentialSource;
    let credential = source.credential(&request)?;
    assert!(matches!(credential, GitCredential::SshAgent { username } if username == "git"));
    Ok(())
}

#[test]
fn request_preserves_absent_username_and_https_fetch() {
    let request = CredentialRequest::new(
        RemoteIdentity::new(RemoteScheme::Https, "example.test".into(), 443),
        None,
        AllowedCredentialKinds {
            default_helper: true,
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
    assert!(!request.allowed().ssh_agent);
    assert!(request.allowed().ssh_key);
    assert!(request.allowed().user_pass_plaintext);
}

#[test]
fn sibling_consumer_can_read_all_credential_variants() {
    assert!(matches!(GitCredential::DefaultHelper, GitCredential::DefaultHelper));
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
