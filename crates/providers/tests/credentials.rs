use std::{collections::HashMap, sync::Mutex};

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential, RemoteIntent,
    SecretBytes,
};
use providers::{KeychainAccount, KeychainBackend, KeychainCredentialSource};
use shared_errors::{Error, Result};

const HOST: &str = "git.example.com";
const USERNAME: &str = "git-user";
const HTTPS_PORT: u16 = 443;
const SECRET: &[u8] = b"test-only-credential-canary";

type AccountKey = (String, String);

#[derive(Default)]
struct MemoryKeychain {
    entries: HashMap<AccountKey, Vec<u8>>,
    reads: Mutex<Vec<AccountKey>>,
}

impl MemoryKeychain {
    fn insert(&mut self, account: &KeychainAccount, secret: &[u8]) {
        self.entries.insert((account.service(), account.username().to_owned()), secret.to_vec());
    }
}

impl KeychainBackend for MemoryKeychain {
    fn secret(&self, account: &KeychainAccount) -> Result<SecretBytes> {
        let key = (account.service(), account.username().to_owned());
        self.reads.lock().unwrap().push(key.clone());
        let bytes = self.entries.get(&key).ok_or_else(|| Error::MissingCredential {
            host: account.host().to_owned(),
            username: Some(account.username().to_owned()),
        })?;
        assert_eq!(bytes, SECRET);
        Ok(SecretBytes::from(bytes.clone()))
    }
}

#[test]
fn missing_credential_yields_typed_error_never_default() {
    let backend = MemoryKeychain::default();
    let account = KeychainAccount::new(HOST, HTTPS_PORT, USERNAME).unwrap();
    let result = account.credential(&backend);
    assert_eq!(backend.reads.lock().unwrap().len(), 1);
    assert!(matches!(result, Err(Error::MissingCredential { host, username })
        if host == HOST && username.as_deref() == Some(USERNAME)));
}

#[test]
fn stored_credential_round_trips_through_test_double() {
    let mut backend = MemoryKeychain::default();
    let account = KeychainAccount::new(HOST, HTTPS_PORT, USERNAME).unwrap();
    backend.insert(&account, SECRET);
    let credential = account.credential(&backend).unwrap();
    let reads = backend.reads.lock().unwrap();
    assert!(!reads.is_empty());
    assert_eq!(reads.len(), backend.entries.len());
    assert_eq!(reads[0], (account.service(), USERNAME.to_owned()));
    assert!(matches!(credential, GitCredential::UserPassPlaintext { username, .. }
        if username == USERNAME));
}

#[test]
fn host_port_and_username_isolate_keychain_entries() {
    let mut backend = MemoryKeychain::default();
    let account = KeychainAccount::new(HOST, HTTPS_PORT, USERNAME).unwrap();
    backend.insert(&account, SECRET);
    let other_host = KeychainAccount::new("other.example.com", HTTPS_PORT, USERNAME).unwrap();
    let other_port = KeychainAccount::new(HOST, 8443, USERNAME).unwrap();
    let other_user = KeychainAccount::new(HOST, HTTPS_PORT, "other-user").unwrap();
    assert!(matches!(other_host.credential(&backend), Err(Error::MissingCredential { .. })));
    assert!(matches!(other_port.credential(&backend), Err(Error::MissingCredential { .. })));
    assert!(matches!(other_user.credential(&backend), Err(Error::MissingCredential { .. })));
    assert_eq!(backend.reads.lock().unwrap().len(), 3);
    assert!(account.credential(&backend).is_ok());
}

#[test]
fn keychain_ssh_policy_requires_the_url_username() {
    let request = CredentialRequest::for_remote_url(
        "ssh://git.example.com/repository.git",
        None,
        AllowedCredentialKinds {
            default_helper: false,
            username: true,
            ssh_agent: true,
            ssh_key: false,
            user_pass_plaintext: false,
        },
        RemoteIntent::Fetch,
    )
    .unwrap();
    let source = KeychainCredentialSource::new(&request, MemoryKeychain::default());
    assert!(matches!(
        source.ssh_transport(&request),
        Err(Error::MissingCredential { username: None, .. })
    ));
}

#[test]
fn invalid_accounts_are_rejected_without_echoing_input() {
    let input = "https://test-only-credential-canary@git.example.com/repo";
    let error = match KeychainAccount::new(input, HTTPS_PORT, USERNAME) {
        Err(error) => error,
        Ok(_) => panic!("URL accepted as host"),
    };
    assert!(!format!("{error:?}").contains("test-only-credential-canary"));
    assert!(!format!("{error}").contains("test-only-credential-canary"));
    assert!(matches!(error, Error::Validation { .. }));
    assert!(KeychainAccount::new(HOST, HTTPS_PORT, "").is_err());
    assert!(KeychainAccount::new(HOST, 0, USERNAME).is_err());
    assert!(KeychainAccount::new(HOST, HTTPS_PORT, "user\nname").is_err());
}

#[test]
fn dns_host_case_is_canonicalized() {
    let lower = KeychainAccount::new(HOST, HTTPS_PORT, USERNAME).unwrap();
    let upper = KeychainAccount::new(&HOST.to_uppercase(), HTTPS_PORT, USERNAME).unwrap();
    assert_eq!(lower.service(), upper.service());
    assert_eq!(lower.host(), upper.host());
}

macro_rules! assert_not_formattable {
    ($kind:ty) => {{
        trait AmbiguousDebug<A> {
            fn check() {}
        }
        impl<T: ?Sized> AmbiguousDebug<()> for T {}
        impl<T: ?Sized + std::fmt::Debug> AmbiguousDebug<u8> for T {}
        let _ = <$kind as AmbiguousDebug<_>>::check;
        trait AmbiguousDisplay<A> {
            fn check() {}
        }
        impl<T: ?Sized> AmbiguousDisplay<()> for T {}
        impl<T: ?Sized + std::fmt::Display> AmbiguousDisplay<u8> for T {}
        let _ = <$kind as AmbiguousDisplay<_>>::check;
    }};
}

#[test]
fn credential_bearing_types_cannot_format_secrets() {
    assert_not_formattable!(SecretBytes);
    assert_not_formattable!(GitCredential);
    assert_not_formattable!(KeychainCredentialSource<MemoryKeychain>);
}
