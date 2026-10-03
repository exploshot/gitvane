use git2::Repository;

use crate::common::script_fixture;

const REMOTE_NAME: &str = "origin";
const REMOTE_URL: &str = "ssh://example.test/repository.git";
const SSH_COMMAND_KEY: &str = "core.sshCommand";
const SSH_HELPER_SCRIPT: &str = "sleep 60 &\nwait\n";
const SSH_HELPER_FILE: &str = "ssh-helper";
const EXPECTED_TIMEOUT_MILLISECONDS: u64 = 30_000;

#[test]
fn remote_show_kills_and_reaps_a_stalled_network_subprocess() {
    let directory = tempfile::tempdir().unwrap();
    let helper = directory.path().join(SSH_HELPER_FILE);
    script_fixture::write_executable(&helper, SSH_HELPER_SCRIPT);
    let repository = Repository::init(directory.path()).unwrap();
    repository.remote(REMOTE_NAME, REMOTE_URL).unwrap();
    repository.config().unwrap().set_str(SSH_COMMAND_KEY, helper.to_str().unwrap()).unwrap();

    let result = git_engine::show_remote(
        directory.path().to_str().unwrap(),
        REMOTE_NAME,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );

    assert!(matches!(
        result,
        Err(shared_errors::Error::GitSubprocessTimeout {
            operation: "remote_show",
            timeout_milliseconds: EXPECTED_TIMEOUT_MILLISECONDS
        })
    ));
}
