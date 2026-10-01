use std::fs;
use std::path::Path;

use git_engine::{GitCredential, RemoteIdentity, RemoteIntent};
use providers::token_credentials::{EnvFileCredentialSource, RedactedToken};
use shared_errors::Error;

const SECRET: &str = "credential-canary-never-print-505";
const REMOTE: &str = "https://git.example.test/repo.git";
const TOKEN_ENV: &str = "GITVANE_TEST_TOKEN_NGG_505";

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

#[cfg(unix)]
#[test]
fn private_token_file_honors_limit_before_trailing_crlf() {
    use providers::contract::auth::MAX_TOKEN_BYTES;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("token");
    private_file(&path);
    let token = "x".repeat(MAX_TOKEN_BYTES);

    fs::write(&path, format!("{token}\r\n")).unwrap();
    let source =
        EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &path).unwrap();
    assert!(source.provider_token_for(&identity(REMOTE)).is_ok());

    fs::write(&path, format!("{token}x\r\n")).unwrap();
    assert!(matches!(
        EnvFileCredentialSource::from_file(identity(REMOTE), RemoteIntent::Fetch, &path),
        Err(Error::CredentialFile { .. })
    ));
}
