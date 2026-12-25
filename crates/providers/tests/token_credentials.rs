use std::fs;
use std::path::Path;
use std::sync::Arc;

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential, RemoteIdentity,
    RemoteIntent,
};
use providers::contract::auth::ApiToken;
use providers::token_credentials::{
    EnvFileCredentialSource, RedactedToken, StoredAccount, StoredProviderCredentialSource,
};
use shared_errors::{AccessRefusal, Error, HelperAnswer};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};

const SECRET: &str = "credential-canary-never-print-505";
const REMOTE: &str = "https://git.example.test/repo.git";
const TOKEN_ENV: &str = "GITVANE_TEST_CREDENTIAL_TOKEN";

fn identity(url: &str) -> RemoteIdentity {
    RemoteIdentity::parse(url).unwrap()
}

#[test]
fn environment_token_is_read_by_name_without_exposing_its_value() {
    unsafe { std::env::set_var(TOKEN_ENV, SECRET) };
    let source =
        EnvFileCredentialSource::from_env(identity(REMOTE), RemoteIntent::Fetch, TOKEN_ENV)
            .unwrap();
    unsafe { std::env::remove_var(TOKEN_ENV) };
    assert!(matches!(
        EnvFileCredentialSource::from_env(identity(REMOTE), RemoteIntent::Fetch, TOKEN_ENV),
        Err(Error::MissingCredential { .. })
    ));
    assert!(matches!(
        EnvFileCredentialSource::from_env(identity(REMOTE), RemoteIntent::Fetch, "BAD=NAME"),
        Err(Error::Validation { .. })
    ));
    assert!(
        matches!(source.credential_for(&identity(REMOTE), RemoteIntent::Fetch, None, true).unwrap(), GitCredential::UserPassPlaintext { username, .. } if username == "oauth2")
    );
    let error = match source.credential_for(&identity(REMOTE), RemoteIntent::Push, None, true) {
        Ok(_) => panic!("mismatched intent was accepted"),
        Err(error) => error,
    };
    assert!(!format!("{error:?} {error}").contains(SECRET));
}

#[cfg(unix)]
fn private_file(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    fs::write(path, SECRET).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[cfg(unix)]
#[test]
fn private_token_refuses_other_hosts_ports_and_intents_without_leaking() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("token");
    private_file(&path);
    let source =
        EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &path).unwrap();
    let attempts = [
        (identity("https://other.example.test/repo.git"), RemoteIntent::Fetch),
        (identity("https://git.example.test:8443/repo.git"), RemoteIntent::Fetch),
        (identity(REMOTE), RemoteIntent::Push),
    ];
    let mut refused = 0;
    for (remote, intent) in attempts {
        let error = match source.credential_for(&remote, intent, None, true) {
            Ok(_) => panic!("mismatched identity was accepted"),
            Err(error) => error,
        };
        assert!(matches!(error, Error::Authentication { .. }));
        assert!(!format!("{error:?} {error}").contains(SECRET));
        refused += 1;
    }
    assert_eq!(refused, 3);
    assert!(matches!(
        source.credential_for(&identity(REMOTE), RemoteIntent::Fetch, None, true).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    assert_eq!(format!("{:?}", RedactedToken::new(SECRET.as_bytes().to_vec())), "[REDACTED]");
}

#[cfg(unix)]
#[test]
fn group_readable_and_symlink_token_files_are_refused() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("token");
    private_file(&path);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let readable = EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &path);
    assert!(matches!(readable, Err(Error::CredentialFile { .. })));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let link = temp.path().join("link");
    symlink(&path, &link).unwrap();
    let linked = EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &link);
    assert!(matches!(linked, Err(Error::CredentialFile { .. })));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(
        EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &path).is_ok()
    );
}

#[cfg(unix)]
#[test]
fn private_token_file_accepts_one_trailing_lf_or_crlf() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("token");
    private_file(&path);

    fs::write(&path, format!("{SECRET}\n")).unwrap();
    let source =
        EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &path).unwrap();
    assert!(source.provider_token_for(&identity(REMOTE)).is_ok());

    fs::write(&path, format!("{SECRET}\r\n")).unwrap();
    let source =
        EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &path).unwrap();
    assert!(source.provider_token_for(&identity(REMOTE)).is_ok());
}

#[cfg(unix)]
#[test]
fn private_token_file_refuses_empty_and_multiline_content() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("token");
    private_file(&path);

    fs::write(&path, "").unwrap();
    assert!(matches!(
        EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &path),
        Err(Error::CredentialFile { .. })
    ));

    fs::write(&path, "\n").unwrap();
    assert!(matches!(
        EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &path),
        Err(Error::CredentialFile { .. })
    ));

    fs::write(&path, format!("{SECRET}\n\n")).unwrap();
    assert!(matches!(
        EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &path),
        Err(Error::CredentialFile { .. })
    ));

    fs::write(&path, format!("{SECRET}\nnext")).unwrap();
    assert!(matches!(
        EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &path),
        Err(Error::CredentialFile { .. })
    ));
}

struct Helper;

impl CredentialSource for Helper {
    fn credential(&self, _: &CredentialRequest) -> shared_errors::Result<GitCredential> {
        Ok(GitCredential::UserPassPlaintext {
            username: "helper".to_owned(),
            secret: SECRET.as_bytes().to_vec().into(),
        })
    }
}

fn account(login: &str) -> StoredAccount {
    let origin = "https://git.example.test:443".to_owned();
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("{}|{origin}|{login}", ProviderKind::Forgejo.label()),
            kind: ProviderKind::Forgejo,
            deployment: ProviderDeployment::SelfHosted,
            account_id: login.to_owned(),
            login: login.to_owned(),
            api_origin: origin.clone(),
            web_origin: origin,
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    StoredAccount { profile, token: Box::new(|| ApiToken::new(SECRET)) }
}

fn username(credential: GitCredential) -> String {
    match credential {
        GitCredential::UserPassPlaintext { username, .. } => username,
        _ => panic!("expected a password"),
    }
}

#[test]
fn every_account_and_then_the_helper_is_tried_once_after_a_refusal() {
    let mut intents = 0;
    for (intent, expected) in [
        (RemoteIntent::Fetch, ["first", "second", "helper"]),
        (RemoteIntent::Push, ["helper", "first", "second"]),
    ] {
        let source = StoredProviderCredentialSource::new(
            identity(REMOTE),
            vec![account("first"), account("second")],
            Arc::new(Helper),
        );
        let allowed = AllowedCredentialKinds {
            default_helper: false,
            username: false,
            ssh_agent: false,
            user_pass_plaintext: true,
        };
        let request = CredentialRequest::for_remote_url(REMOTE, None, allowed, intent).unwrap();
        let mut tried = vec![username(source.credential(&request).unwrap())];
        for refusal in [AccessRefusal::NotFound, AccessRefusal::Denied] {
            let next = source.credential_after_refusal(&request, refusal).unwrap().unwrap();
            tried.push(username(next));
        }
        assert_eq!(tried, expected);
        let refused = match source.credential_after_refusal(&request, AccessRefusal::Denied) {
            Err(error) => error,
            Ok(_) => panic!("a fourth credential was offered"),
        };
        assert!(
            matches!(
                &refused,
                Error::AccountRefused {
                    accounts,
                    refusal: AccessRefusal::Denied,
                    helper: HelperAnswer::Refused,
                    ..
                } if *accounts == ["first", "second"]
            ),
            "{refused}"
        );
        assert!(!format!("{refused:?} {refused}").contains(SECRET));
        intents += 1;
    }
    assert_eq!(intents, 2);
}
