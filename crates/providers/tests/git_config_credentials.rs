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
        source.finish(Some(authenticated)).unwrap();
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
fn missing_helper_is_a_credential_refusal() {
    let temp = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = helper_script(temp.path(), "#!/bin/sh\nprintf 'quit=1\\n'\n");
    configure_helper(&repository, &script);
    let source = GitConfigCredentialSource::new(repository.workdir().unwrap().to_path_buf());
    let error = match source.credential(&request()) {
        Ok(_) => panic!("missing credential was accepted"),
        Err(error) => error,
    };
    assert!(matches!(error, shared_errors::Error::MissingCredential { .. }));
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
