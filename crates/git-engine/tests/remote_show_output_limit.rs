use git2::{Repository, Signature};

const REMOTE_NAME: &str = "origin";
const REMOTE_BRANCH_COUNT: usize = 40_000;
const BRANCH_PADDING: &str = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";
const EMPTY_TREE_MESSAGE: &str = "remote output fixture";
const TEST_AUTHOR: &str = "Output Limit Fixture";
const TEST_EMAIL: &str = "output-limit@example.test";
const FETCH_REFSPEC: &str = "+refs/heads/*:refs/remotes/origin/*";

fn show_branches(count: usize) -> Result<git_engine::RemoteShowOutcome, shared_errors::Error> {
    let directory = tempfile::tempdir().unwrap();
    let local = Repository::init(directory.path()).unwrap();
    let remote_path = directory.path().join("remote.git");
    let remote = Repository::init_bare(&remote_path).unwrap();
    let tree = remote.find_tree(remote.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let signature = Signature::now(TEST_AUTHOR, TEST_EMAIL).unwrap();
    let commit = remote
        .commit(Some("refs/heads/main"), &signature, &signature, EMPTY_TREE_MESSAGE, &tree, &[])
        .unwrap();
    remote.set_head("refs/heads/main").unwrap();
    for branch_index in 0..count {
        let branch = format!("refs/heads/generated/{BRANCH_PADDING}-{branch_index:05}");
        remote.reference(&branch, commit, false, EMPTY_TREE_MESSAGE).unwrap();
    }
    let remote_url = remote_path.to_str().unwrap();
    local.remote(REMOTE_NAME, remote_url).unwrap();
    local.config().unwrap().set_str("remote.origin.fetch", FETCH_REFSPEC).unwrap();

    git_engine::show_remote(
        directory.path().to_str().unwrap(),
        REMOTE_NAME,
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
}

#[test]
fn remote_show_rejects_oversized_advertised_branch_output() {
    let result = show_branches(REMOTE_BRANCH_COUNT);

    assert!(matches!(
        result,
        Err(shared_errors::Error::OutputLimitExceeded {
            operation: "remote_show",
            limit: 8_388_608
        })
    ));
}

#[test]
fn remote_show_and_add_have_no_git_process_delegation() {
    const CHILD: &str = "GITVANE_TEST_NATIVE_REMOTE_SHOW_ADD";
    const COMPLETED: &str = "native remote show and add completed";
    if std::env::var_os(CHILD).is_none() {
        let name = std::thread::current().name().unwrap().to_owned();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains(COMPLETED), "{output:?}");
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path().join("local")).unwrap();
    let remote = Repository::init_bare(directory.path().join("remote.git")).unwrap();
    let programs = directory.path().join("programs");
    std::fs::create_dir(&programs).unwrap();
    crate::common::script_fixture::write_executable(&programs.join("git"), "exit 91\n");
    unsafe {
        std::env::set_var("PATH", &programs);
    }
    let path = repository.workdir().unwrap().to_str().unwrap();
    let environment = git_engine::GitEnvironmentPolicy::ScrubInherited;
    let added =
        git_engine::add_remote(path, "origin", remote.path().to_str().unwrap(), environment)
            .unwrap();
    assert_eq!(added.exit_code, 0);
    assert_eq!(repository.remotes().unwrap().len(), 1);
    let shown = git_engine::show_remote(
        path,
        "origin",
        &git_engine::MissingCredentialSource,
        environment,
        &|| Ok(()),
    )
    .unwrap();
    assert_eq!(shown.exit_code, 0);
    assert!(!shown.stdout.is_empty());
    println!("{COMPLETED}");
}

#[test]
fn remote_show_accepts_output_between_old_and_eight_mebibyte_limits() {
    let result = show_branches(2_000).unwrap();
    assert_eq!(result.exit_code, 0);
    assert!(result.stdout.len() > 256 * 1024);
    assert!(result.stdout.len() < 8 * 1024 * 1024);
}
