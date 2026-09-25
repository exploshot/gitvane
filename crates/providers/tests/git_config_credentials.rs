#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, GitCredential, RemoteIntent,
};
use providers::git_config_credentials::GitConfigCredentialSource;

const REMOTE_URL: &str = "https://example.test/repository.git";
const SECRET: &str = "helper-secret-never-print";

fn request() -> CredentialRequest {
    CredentialRequest::for_remote_url(
        REMOTE_URL,
        None,
        AllowedCredentialKinds {
            default_helper: false,
            username: false,
            ssh_agent: false,
            ssh_key: false,
            user_pass_plaintext: true,
        },
        RemoteIntent::Fetch,
    )
    .unwrap()
}

fn configure_helper(repository: &git2::Repository, script: &Path) {
    use std::io::Write;

    let mut config =
        std::fs::OpenOptions::new().append(true).open(repository.path().join("config")).unwrap();
    writeln!(config, "[credential]\n\thelper =\n\thelper = !{}", script.display()).unwrap();
}

fn helper_script(directory: &Path, body: &str) -> std::path::PathBuf {
    let script = directory.join("credential-helper.sh");
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    script
}

#[test]
fn configured_helper_fills_and_receives_approve_and_reject() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let log = temp.path().join("helper-actions");
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={SECRET}\\n'; fi\n",
            log.display()
        ),
    );
    configure_helper(&repository, &script);
    let population = [true, false];
    for authenticated in population {
        let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
        let credential = source.credential(&request()).unwrap();
        assert!(
            matches!(credential, GitCredential::UserPassPlaintext { username, .. } if username == "fixture-user")
        );
        source.finish(authenticated).unwrap();
    }
    let actions = std::fs::read_to_string(log).unwrap();
    assert!(actions.lines().count() >= 1);
    assert_eq!(actions.lines().count(), population.len() * 2);
    assert_eq!(actions.lines().collect::<Vec<_>>(), ["get", "store", "get", "erase"]);
    assert!(!actions.contains(SECRET));
}

#[test]
fn helper_with_mismatched_host_is_refused_without_disclosing_secret() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = get ]; then printf 'protocol=https\\nhost=other.test\\nusername=fixture-user\\npassword={SECRET}\\n'; fi\n"
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
    let error = match source.credential(&request()) {
        Ok(_) => panic!("mismatched host credential was accepted"),
        Err(error) => error,
    };
    assert!(!error.to_string().contains(SECRET));
}

#[test]
fn empty_helper_failure_is_distinct_from_a_missing_git_binary() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(temp.path(), "#!/bin/sh\nexit 0\n");
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
    let error = match source.credential(&request()) {
        Ok(_) => panic!("missing credential was accepted"),
        Err(error) => error,
    };
    assert!(matches!(error, shared_errors::Error::Git { operation: "credential", .. }));
}

#[test]
fn helper_attributes_and_long_password_are_returned_to_store() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let stored = temp.path().join("stored");
    let password = "p".repeat(4096);
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={password}\\npassword_expiry_utc=4102444800\\noauth_refresh_token=refresh-canary\\n'; else cat > '{}'; fi\n",
            stored.display()
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    source.authenticated();
    assert!(source.warning().is_none());
    let data = std::fs::read_to_string(stored).unwrap();
    assert!(data.contains("password_expiry_utc=4102444800"));
    assert!(data.contains("oauth_refresh_token=refresh-canary"));
    assert!(data.contains(&format!("password={password}")));
}

#[test]
fn rejected_helper_credential_is_erased_before_refill() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let log = temp.path().join("actions");
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={SECRET}\\n'; fi\n",
            log.display()
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    let actions = std::fs::read_to_string(log).unwrap();
    let observed: Vec<_> = actions.lines().collect();
    assert!(observed.len() >= 1);
    assert_eq!(observed, ["get", "erase", "get"]);
}

#[test]
fn erase_failure_warns_and_does_not_block_refill() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={SECRET}\\n'; elif [ \"$1\" = erase ]; then sleep 6; fi\n"
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    assert!(source.warning().is_some());
}

#[test]
fn store_failure_is_a_warning_after_authentication() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword={SECRET}\\n'; else sleep 6; fi\n"
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
    source.authenticated();
    assert!(source.warning().is_some());
}

#[test]
fn helper_username_must_match_url_username() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        &format!("#!/bin/sh\nprintf 'username=other-user\\npassword={SECRET}\\n'\n"),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
    let request = CredentialRequest::for_remote_url(
        "https://expected-user@example.test/repository.git",
        Some("expected-user"),
        request().allowed(),
        RemoteIntent::Fetch,
    )
    .unwrap();
    let error = match source.credential(&request) {
        Ok(_) => panic!("mismatched username was accepted"),
        Err(error) => error,
    };
    assert!(matches!(error, shared_errors::Error::Validation { .. }));
    assert!(!error.to_string().contains(SECRET));
}

#[test]
fn helper_non_default_port_must_match_authority() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        &format!(
            "#!/bin/sh\nprintf 'protocol=https\\nhost=example.test\\nusername=fixture-user\\npassword={SECRET}\\n'\n"
        ),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
    let request = CredentialRequest::for_remote_url(
        "https://example.test:8443/repository.git",
        None,
        request().allowed(),
        RemoteIntent::Fetch,
    )
    .unwrap();
    let error = match source.credential(&request) {
        Ok(_) => panic!("mismatched port was accepted"),
        Err(error) => error,
    };
    assert!(matches!(error, shared_errors::Error::Validation { .. }));
}

#[test]
fn helper_output_cap_terminates_an_oversized_fill() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let long_password = "p".repeat(70_000);
    let script = helper_script(
        temp.path(),
        &format!("#!/bin/sh\nprintf 'username=fixture-user\\npassword={long_password}\\n'\n"),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
    let error = match source.credential(&request()) {
        Ok(_) => panic!("oversized helper output was accepted"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("limit"));
}

#[test]
fn interactive_fill_can_exceed_the_store_timeout() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(
        temp.path(),
        &format!("#!/bin/sh\nsleep 6\nprintf 'username=fixture-user\\npassword={SECRET}\\n'\n"),
    );
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
    assert!(matches!(
        source.credential(&request()).unwrap(),
        GitCredential::UserPassPlaintext { .. }
    ));
}

#[test]
fn ssh_remote_uses_the_agent_before_private_keys() {
    let temp = tempfile::tempdir().unwrap();
    let source = GitConfigCredentialSource::new(temp.path().to_path_buf());
    let request = CredentialRequest::for_remote_url(
        "ssh://git@example.test/repository.git",
        Some("git"),
        AllowedCredentialKinds {
            default_helper: false,
            username: false,
            ssh_agent: true,
            ssh_key: true,
            user_pass_plaintext: false,
        },
        RemoteIntent::Fetch,
    )
    .unwrap();
    let credential = source.credential(&request).unwrap();
    assert!(matches!(credential, GitCredential::SshAgent { username } if username == "git"));
}
