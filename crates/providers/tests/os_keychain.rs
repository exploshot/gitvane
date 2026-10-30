use std::{any::Any, sync::Once};

use git_engine::GitCredential;
use keyring::{
    credential::{Credential, CredentialApi, CredentialBuilderApi},
    mock::MockCredential,
};
use providers::{KeychainAccount, OsKeychain};
use shared_errors::{CredentialStoreUnavailableReason, Error};

const HOST: &str = "git.example.com";
const PORT: u16 = 443;
const SECRET: &[u8] = b"os-adapter-test-secret-canary";
const ERROR_CANARY: &str = "error-payload-secret-canary";
static INITIALIZE: Once = Once::new();

struct FixtureBuilder;

impl CredentialBuilderApi for FixtureBuilder {
    fn build(
        &self,
        target: Option<&str>,
        service: &str,
        user: &str,
    ) -> keyring::Result<Box<Credential>> {
        assert!(target.is_none());
        assert_eq!(service, KeychainAccount::new(HOST, PORT, user).unwrap().service());
        let credential = MockCredential::default();
        match user {
            "stored" => {
                credential.set_secret(SECRET)?;
                assert_eq!(credential.get_secret()?, SECRET);
            }
            "empty" => credential.set_secret(b"")?,
            "missing" => {}
            "read-error" => credential.set_error(keyring::Error::Invalid(
                ERROR_CANARY.to_owned(),
                ERROR_CANARY.to_owned(),
            )),
            "entry-error" => {
                return Err(keyring::Error::Invalid(
                    ERROR_CANARY.to_owned(),
                    ERROR_CANARY.to_owned(),
                ));
            }
            _ => panic!("unrecognized fixture"),
        }
        Ok(Box::new(credential))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn account(user: &str) -> KeychainAccount {
    INITIALIZE.call_once(|| keyring::set_default_credential_builder(Box::new(FixtureBuilder)));
    KeychainAccount::new(HOST, PORT, user).unwrap()
}

#[test]
fn os_adapter_missing_credential_yields_typed_error() {
    assert!(matches!(
        account("missing").credential(&OsKeychain),
        Err(Error::MissingCredential { host, username })
            if host == HOST && username.as_deref() == Some("missing")
    ));
}

#[test]
fn os_adapter_empty_secret_never_becomes_default_credential() {
    assert!(matches!(
        account("empty").credential(&OsKeychain),
        Err(Error::MissingCredential { .. })
    ));
}

#[test]
fn os_adapter_stored_secret_round_trips_through_mock() {
    assert!(matches!(
        account("stored").credential(&OsKeychain),
        Ok(GitCredential::UserPassPlaintext { username, .. }) if username == "stored"
    ));
}

fn assert_sanitized_error(user: &str) {
    let error = match account(user).credential(&OsKeychain) {
        Err(error) => error,
        Ok(_) => panic!("keychain failure did not propagate"),
    };
    assert!(matches!(
        error,
        Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::Unrecognised
        }
    ));
    assert!(!format!("{error:?}").contains(ERROR_CANARY));
    assert!(!format!("{error}").contains(ERROR_CANARY));
}

#[test]
fn os_adapter_read_error_debug_and_display_contain_no_secret() {
    assert_sanitized_error("read-error");
}

#[test]
fn os_adapter_entry_error_debug_and_display_contain_no_secret() {
    assert_sanitized_error("entry-error");
}
