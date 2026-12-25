use crate::common;
use test_support::commit_child_tree;

use common::{assert_failure, assert_success, json_in};
use gitvane_cli::reply::{EXIT_CONFLICT, EXIT_CREDENTIAL, EXIT_REFUSED};
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;

const UNBORN_REMOTE_HEAD: &str = "refs/heads/remote-default";
const GIT_PULL_DIVERGED_EXIT: i32 = 128;
const GIT_PULL_REBASE_CONFLICT_EXIT: i32 = 1;

#[cfg(unix)]
static CREDENTIAL_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(unix)]
struct CredentialEnvironment {
    _lock: std::sync::MutexGuard<'static, ()>,
    previous: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

#[cfg(unix)]
impl CredentialEnvironment {
    fn new(directory: &Path) -> Self {
        const KEYS: [&str; 7] = [
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_SYSTEM",
            "GIT_CONFIG_NOSYSTEM",
            "GIT_ASKPASS",
            "SSH_ASKPASS",
            "GIT_TERMINAL_PROMPT",
            "HOME",
        ];
        let lock = CREDENTIAL_ENV_LOCK.lock().unwrap();
        let previous = KEYS.iter().map(|key| (*key, std::env::var_os(key))).collect();
        let home = directory.join("home");
        std::fs::create_dir(&home).unwrap();
        let global = directory.join("global.gitconfig");
        std::fs::write(&global, "").unwrap();
        unsafe { std::env::set_var("GIT_CONFIG_GLOBAL", global) };
        unsafe { std::env::set_var("GIT_CONFIG_NOSYSTEM", "1") };
        unsafe { std::env::set_var("GIT_TERMINAL_PROMPT", "0") };
        unsafe { std::env::set_var("HOME", home) };
        unsafe { std::env::remove_var("GIT_CONFIG_SYSTEM") };
        unsafe { std::env::remove_var("GIT_ASKPASS") };
        unsafe { std::env::remove_var("SSH_ASKPASS") };
        Self { _lock: lock, previous }
    }
}

#[cfg(unix)]
impl Drop for CredentialEnvironment {
    fn drop(&mut self) {
        for (key, value) in &self.previous {
            match value {
                Some(value) => unsafe { std::env::set_var(*key, value) },
                None => unsafe { std::env::remove_var(*key) },
            }
        }
    }
}

#[cfg(unix)]
fn credential_source_fixture(
    script_body: &str,
) -> (
    tempfile::TempDir,
    CredentialEnvironment,
    std::sync::Arc<providers::git_config_credentials::GitConfigCredentialSource>,
) {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let environment = CredentialEnvironment::new(temp.path());
    let repository = git2::Repository::init(temp.path().join("repository")).unwrap();
    let script = temp.path().join("helper.sh");
    std::fs::write(&script, script_body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut config =
        std::fs::OpenOptions::new().append(true).open(repository.path().join("config")).unwrap();
    writeln!(config, "[credential]\n\thelper =\n\thelper = !{}", script.display()).unwrap();
    let source = std::sync::Arc::new(
        providers::git_config_credentials::GitConfigCredentialSource::with_interaction(
            repository.workdir().unwrap().to_path_buf(),
            false,
        ),
    );
    (temp, environment, source)
}

#[cfg(unix)]
fn fixture_credential_request() -> git_engine::CredentialRequest {
    git_engine::CredentialRequest::for_remote_url(
        "https://auth-fixture.invalid/repository.git",
        None,
        git_engine::AllowedCredentialKinds {
            default_helper: false,
            username: false,
            ssh_agent: false,
            user_pass_plaintext: true,
        },
        git_engine::RemoteIntent::Fetch,
    )
    .unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn local_auth_failure_erases_helper_credential_without_masking_error() {
    use git_engine::CredentialSource;

    let script = "#!/bin/sh\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword=secret\\n'; elif [ \"$1\" = erase ]; then echo erase >> ../erased; sleep 6; fi\n";
    let (temp, _environment, source) = credential_source_fixture(script);
    assert!(matches!(
        source.credential(&fixture_credential_request()).unwrap(),
        git_engine::GitCredential::UserPassPlaintext { .. }
    ));
    let error = shared_errors::Error::Authentication {
        host: "auth-fixture.invalid".to_owned(),
        username: None,
    };
    let failure = match gitvane_cli::target::settle_transport_result(source, Err(error)).await {
        Ok(_) => panic!("authentication failure was masked"),
        Err(failure) => failure,
    };
    assert_eq!(failure.code(), "authentication");
    assert_eq!(failure.exit_code(), EXIT_CREDENTIAL);
    assert!(failure.warning().is_some());
    assert!(temp.path().join("erased").exists());
}

fn init_bare_remote(root: &Path, name: &str) -> PathBuf {
    let bare_path = root.join(name);
    git2::Repository::init_bare(&bare_path).unwrap();
    bare_path
}

fn add_remote(repo: &git2::Repository, name: &str, bare_path: &Path) {
    repo.remote(name, bare_path.to_str().unwrap()).unwrap();
}

fn commit_in_bare(bare: &git2::Repository, branch: &str, parent: git2::Oid) -> git2::Oid {
    let signature = test_support::signature("Remote fixture", "remote@example.invalid");
    commit_child_tree(
        bare,
        Some(&format!("refs/heads/{branch}")),
        parent,
        &[("advance.txt", "advanced\n")],
        "advance",
        &signature,
    )
}

#[test]
fn push_publishes_a_new_branch() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "push-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);

    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &branch]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");
    let outcome = &reply["result"]["data"];
    assert_eq!(outcome["remoteName"], "origin");
    assert_eq!(outcome["branchName"], branch);
    assert_eq!(outcome["localOid"], fixture.head.to_string());

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let published = bare.find_reference(&format!("refs/heads/{branch}")).unwrap();
    assert_eq!(published.target(), Some(fixture.head));
}

#[test]
fn push_publishes_lightweight_and_annotated_tags() {
    const EXPECTED_TAGS: usize = 2;
    const LIGHTWEIGHT_TAG: &str = "light1";
    const ANNOTATED_TAG: &str = "ann1";

    let fixture = common::repository();
    let signature = crate::common::signature();
    fixture
        .repo
        .tag_lightweight(
            LIGHTWEIGHT_TAG,
            fixture.repo.find_commit(fixture.head).unwrap().as_object(),
            false,
        )
        .unwrap();
    fixture
        .repo
        .tag(
            ANNOTATED_TAG,
            fixture.repo.find_commit(fixture.head).unwrap().as_object(),
            &signature,
            "annotated tag",
            false,
        )
        .unwrap();
    let tag_count = fixture.repo.tag_names(None).unwrap().iter().flatten().count();
    assert_eq!(tag_count, EXPECTED_TAGS);

    let bare_path = init_bare_remote(fixture.temp.path(), "push-tags-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);

    for tag_name in [LIGHTWEIGHT_TAG, ANNOTATED_TAG] {
        let (exit, reply) = json_in(&fixture.path, ["push", "origin", tag_name]);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "push", "pushRefspec");

        let local = fixture.repo.find_reference(&format!("refs/tags/{tag_name}")).unwrap();
        let bare = git2::Repository::open_bare(&bare_path).unwrap();
        let published = bare.find_reference(&format!("refs/tags/{tag_name}")).unwrap();
        assert_eq!(published.target(), local.target());
        let local_object = fixture.repo.find_object(local.target().unwrap(), None).unwrap();
        let published_object = bare.find_object(published.target().unwrap(), None).unwrap();
        assert_eq!(published_object.kind(), local_object.kind());
        assert_eq!(published_object.id(), local_object.id());
        if tag_name == ANNOTATED_TAG {
            assert_eq!(published_object.kind(), Some(git2::ObjectType::Tag));
        }
        let local_commit = local.peel_to_commit().unwrap();
        let published_commit = published.peel_to_commit().unwrap();
        assert_eq!(published_commit.id(), local_commit.id());
    }
}

#[test]
fn push_set_upstream_publishes_a_new_branch_from_mismatched_or_missing_upstream() {
    let fixture = common::repository();
    let bare_path = init_bare_remote(fixture.temp.path(), "publish-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let fork_path = init_bare_remote(fixture.temp.path(), "publish-fork.git");
    add_remote(&fixture.repo, "fork", &fork_path);
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .reference("refs/remotes/origin/main", fixture.head, true, "tracking fixture")
        .unwrap();
    for (name, tracked) in [("ci/3941", Some("origin/main")), ("ci/3942", None)] {
        let mut branch = fixture.repo.branch(name, &commit, false).unwrap();
        if tracked.is_some() {
            branch.set_upstream(tracked).unwrap();
        }
        fixture.repo.set_head(&format!("refs/heads/{name}")).unwrap();

        let (exit, reply) = json_in(&fixture.path, ["push", "--set-upstream"]);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "push", "pushRefspec");

        let bare = git2::Repository::open_bare(&bare_path).unwrap();
        let published = bare.find_reference(&format!("refs/heads/{name}")).unwrap();
        assert_eq!(published.target(), Some(fixture.head));
        let local = fixture.repo.find_branch(name, git2::BranchType::Local).unwrap();
        let upstream = local.upstream().unwrap();
        assert_eq!(upstream.get().name().unwrap(), format!("refs/remotes/origin/{name}"));
    }
    let name = "refs/tags/v1";
    fixture.repo.branch(name, &commit, false).unwrap();
    fixture.repo.set_head(&format!("refs/heads/{name}")).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["push", "--set-upstream"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let published = bare.find_reference(&format!("refs/heads/{name}")).unwrap();
    assert_eq!(published.target(), Some(fixture.head));
    assert!(bare.find_reference(name).is_err());
    let local = fixture.repo.find_branch(name, git2::BranchType::Local).unwrap();
    assert_eq!(
        local.upstream().unwrap().get().name().unwrap(),
        format!("refs/remotes/origin/{name}")
    );
    let config = fixture.repo.config().unwrap();
    assert_eq!(config.get_string(&format!("branch.{name}.remote")).unwrap(), "origin");
    assert_eq!(
        config.get_string(&format!("branch.{name}.merge")).unwrap(),
        format!("refs/heads/{name}")
    );

    let name = "ci/3943";
    let mut branch = fixture.repo.branch(name, &commit, false).unwrap();
    branch.set_upstream(Some("origin/main")).unwrap();
    fixture.repo.set_head(&format!("refs/heads/{name}")).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["push", "fork", "--set-upstream"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");
    let fork = git2::Repository::open_bare(&fork_path).unwrap();
    let published = fork.find_reference(&format!("refs/heads/{name}")).unwrap();
    assert_eq!(published.target(), Some(fixture.head));
    let local = fixture.repo.find_branch(name, git2::BranchType::Local).unwrap();
    let upstream = local.upstream().unwrap();
    assert_eq!(upstream.get().name().unwrap(), format!("refs/remotes/fork/{name}"));

    let (exit, reply) = json_in(&fixture.path, ["push", "fork"]);
    assert_ne!(exit, 0, "{reply}");
}

#[test]
fn fetch_updates_remote_tracking_refs() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "fetch-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", &branch]);
    assert_eq!(seed.0, 0, "{}", seed.1);

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let advanced = commit_in_bare(&bare, &branch, fixture.head);

    let (exit, reply) = json_in(&fixture.path, ["fetch", "origin", "--prune"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "fetch", "fetch");
    let updates = reply["result"]["data"]["updates"].as_array().unwrap();
    assert!(!updates.is_empty(), "expected at least 1 ref update, got {}", updates.len());
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["newOid"], advanced.to_string());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let tracking = repo.find_reference(&format!("refs/remotes/origin/{branch}")).unwrap();
    assert_eq!(tracking.target(), Some(advanced));
}

#[test]
fn fetch_pruning_configuration_matches_git() {
    const SIDE_REF: &str = "refs/heads/side";
    const SIDE_TRACKING: &str = "refs/remotes/origin/side";
    const GLOBAL_PRUNE: &str = "fetch.prune";
    const REMOTE_PRUNE: &str = "remote.origin.prune";
    const SCENARIOS: [(Option<bool>, Option<bool>, bool, bool); 4] = [
        (Some(true), None, false, true),
        (Some(false), Some(true), false, true),
        (Some(true), Some(false), false, false),
        (Some(false), Some(false), true, true),
    ];
    for (global, remote, flag, expected_pruned) in SCENARIOS {
        let gv = common::repository();
        let branch = gv.repo.head().unwrap().shorthand().unwrap().to_owned();
        let bare_path = init_bare_remote(gv.temp.path(), "prune-remote.git");
        add_remote(&gv.repo, "origin", &bare_path);
        let seeded = json_in(&gv.path, ["push", "origin", &branch]);
        assert_eq!(seeded.0, 0, "{}", seeded.1);
        let bare = git2::Repository::open_bare(&bare_path).unwrap();
        bare.reference_symbolic("HEAD", &format!("refs/heads/{branch}"), true, "fixture").unwrap();
        bare.reference(SIDE_REF, gv.head, true, "fixture").unwrap();
        let stock_path = gv.temp.path().join("stock-prune");
        let stock = git2::Repository::clone(bare_path.to_str().unwrap(), &stock_path).unwrap();
        let initial = json_in(&gv.path, ["fetch", "origin"]);
        assert_eq!(initial.0, 0, "{}", initial.1);
        assert!(gv.repo.find_reference(SIDE_TRACKING).is_ok());
        assert!(stock.find_reference(SIDE_TRACKING).is_ok());
        bare.find_reference(SIDE_REF).unwrap().delete().unwrap();
        for repository in [&gv.repo, &stock] {
            let mut config = repository.config().unwrap();
            if let Some(value) = global {
                config.set_bool(GLOBAL_PRUNE, value).unwrap();
            }
            if let Some(value) = remote {
                config.set_bool(REMOTE_PRUNE, value).unwrap();
            }
        }
        let mut stock_command = test_support::git_command(&stock_path);
        stock_command.args(["fetch", "origin"]);
        let mut gv_arguments = vec!["fetch", "origin"];
        if flag {
            stock_command.arg("--prune");
            gv_arguments.push("--prune");
        }
        let stock_output = stock_command.output().unwrap();
        let gv_output = common::gv_in(&gv.path, gv_arguments);
        assert!(stock_output.status.success(), "{stock_output:?}");
        assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
        let stock_pruned = stock.find_reference(SIDE_TRACKING).is_err();
        let gv_pruned = gv.repo.find_reference(SIDE_TRACKING).is_err();
        assert_eq!(stock_pruned, expected_pruned);
        assert_eq!(gv_pruned, stock_pruned);
    }
}

#[test]
fn pull_fast_forwards_the_current_branch() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "pull-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(seed.0, 0, "{}", seed.1);

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let advanced = commit_in_bare(&bare, &branch, fixture.head);
    let refreshed = json_in(&fixture.path, ["fetch", "origin"]);
    assert_eq!(refreshed.0, 0, "{}", refreshed.1);

    let (exit, reply) = json_in(&fixture.path, ["pull", "--policy", "fast-forward-only"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "pull", "pull");
    let outcome = &reply["result"]["data"];
    assert_eq!(outcome["status"], "fastForwarded");
    assert_eq!(outcome["headOid"], advanced.to_string());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(repo.head().unwrap().target(), Some(advanced));
}

#[test]
fn pull_stashes_blocking_changes_only_when_asked() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "pull-stash-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(seed.0, 0, "{}", seed.1);
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let advanced = commit_in_bare(&bare, &branch, fixture.head);
    std::fs::write(fixture.path.join("advance.txt"), "local change\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["pull", "--policy", "fast-forward-only"]);
    assert_ne!(exit, 0, "{reply}");
    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(repo.head().unwrap().target(), Some(fixture.head));

    let (exit, reply) = json_in(
        &fixture.path,
        ["pull", "--policy", "fast-forward-only", "--stash", "--include-untracked"],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(repo.head().unwrap().target(), Some(advanced));
}

fn pull_without_policy_in(repository: &Path, global_config: &Path) -> (i32, serde_json::Value) {
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(repository)
        .args(["--json", "pull"])
        .env("GIT_CONFIG_GLOBAL", global_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

#[test]
fn pull_without_policy_fetches_divergence_then_requests_a_policy() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "pull-no-policy-diverged.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seeded = json_in(&fixture.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(seeded.0, 0, "{}", seeded.1);
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let tree = parent.tree().unwrap();
    let signature = crate::common::signature();
    let local_tip = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "local", &tree, &[&parent])
        .unwrap();
    drop(tree);
    drop(parent);
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let remote_tip = commit_in_bare(&bare, &branch, fixture.head);
    let global_config = fixture.temp.path().join("empty-global-config");
    std::fs::write(&global_config, "").unwrap();
    let (exit, reply) = pull_without_policy_in(&fixture.path, &global_config);
    assert_failure(&reply, "validation", "invalid_input");
    assert_ne!(exit, 0);
    assert!(reply["message"].as_str().unwrap().contains("pull requires --policy"));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(local_tip));
    let tracking_ref = format!("refs/remotes/origin/{branch}");
    assert_eq!(fixture.repo.find_reference(&tracking_ref).unwrap().target(), Some(remote_tip));
}

#[test]
fn pull_fast_forward_refusal_matches_git_exit_and_preserves_head() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "pull-diverged-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(seed.0, 0, "{}", seed.1);

    std::fs::write(fixture.path.join(common::TRACKED), "local change\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = crate::common::signature();
    let local_tip = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "local change", &tree, &[&parent])
        .unwrap();
    drop(tree);
    drop(parent);
    drop(index);

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let remote_tip = commit_in_bare(&bare, &branch, fixture.head);
    fixture.repo.config().unwrap().set_str("pull.ff", "only").unwrap();
    let stock = test_support::git_command(&fixture.path).args(["pull"]).output().unwrap();
    assert_eq!(stock.status.code(), Some(GIT_PULL_DIVERGED_EXIT));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(local_tip));

    let (exit, reply) = json_in(&fixture.path, ["pull"]);
    assert_eq!(exit, i32::from(EXIT_REFUSED), "{reply}");
    assert_eq!(reply["status"], "failure", "{reply}");
    assert_eq!(reply["code"], "incomplete_outcome", "{reply}");
    assert_eq!(reply["class"], "refused", "{reply}");
    assert_eq!(reply["command"], "pull", "{reply}");
    assert_eq!(reply["result"]["operation"], "pull", "{reply}");
    let outcome = &reply["result"]["data"];
    assert_eq!(outcome["status"], "refused");
    assert_eq!(outcome["refusalReason"], "diverged");
    assert_eq!(outcome["headOid"], local_tip.to_string());
    assert_eq!(outcome["targetOid"], remote_tip.to_string());
    assert_eq!(fixture.repo.head().unwrap().target(), Some(local_tip));

    let plain = common::gv_in(&fixture.path, ["pull", "--policy", "fast-forward-only"]);
    assert_eq!(plain.status.code(), Some(i32::from(EXIT_REFUSED)));
    assert!(String::from_utf8_lossy(&plain.stdout).contains("status: refused"));
}

#[test]
fn pull_rebase_conflict_uses_native_pause_and_cli_continuation() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "pull-conflict-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(seed.0, 0, "{}", seed.1);
    test_support::configure_identity(&fixture.repo, common::AUTHOR, common::EMAIL);

    std::fs::write(fixture.path.join(common::TRACKED), "local change\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let local_tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = crate::common::signature();
    let local_tip = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "local change", &local_tree, &[&parent])
        .unwrap();
    drop(local_tree);
    drop(parent);
    drop(index);

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let remote_parent = bare.find_commit(fixture.head).unwrap();
    let remote_tree = remote_parent.tree().unwrap();
    let mut builder = bare.treebuilder(Some(&remote_tree)).unwrap();
    let blob = bare.blob(b"remote change\n").unwrap();
    builder.insert(common::TRACKED, blob, 0o100644).unwrap();
    let tree = bare.find_tree(builder.write().unwrap()).unwrap();
    bare.commit(
        Some(&format!("refs/heads/{branch}")),
        &signature,
        &signature,
        "remote change",
        &tree,
        &[&remote_parent],
    )
    .unwrap();

    let stock =
        test_support::git_command(&fixture.path).args(["pull", "--rebase"]).output().unwrap();
    assert_eq!(stock.status.code(), Some(GIT_PULL_REBASE_CONFLICT_EXIT));
    assert!(fixture.repo.state() != git2::RepositoryState::Clean);
    let abort =
        test_support::git_command(&fixture.path).args(["rebase", "--abort"]).output().unwrap();
    assert!(abort.status.success(), "{}", String::from_utf8_lossy(&abort.stderr));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(local_tip));

    let (pull_exit, pull_reply) = json_in(&fixture.path, ["pull", "--policy", "rebase"]);
    assert_eq!(pull_exit, i32::from(EXIT_CONFLICT), "{pull_reply}");
    assert_eq!(pull_reply["status"], "failure", "{pull_reply}");
    assert_eq!(pull_reply["code"], "incomplete_outcome", "{pull_reply}");
    assert_eq!(pull_reply["class"], "conflict", "{pull_reply}");
    assert_eq!(pull_reply["command"], "pull", "{pull_reply}");
    assert_eq!(pull_reply["result"]["operation"], "pull", "{pull_reply}");
    assert_eq!(pull_reply["result"]["data"]["status"], "paused");
    let paused_repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(paused_repo.state(), git2::RepositoryState::RebaseInteractive);
    let conflicts =
        paused_repo.index().unwrap().conflicts().unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert!(!conflicts.is_empty());
    assert_eq!(conflicts.len(), 1);
    let (list_exit, list_reply) = json_in(&fixture.path, ["conflicts", "list"]);
    assert_eq!(list_exit, 0, "{list_reply}");
    assert_success(&list_reply, "conflicts.list", "mergeConflicts");
    let listed = list_reply["result"]["data"].as_array().unwrap();
    assert!(!listed.is_empty());
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["path"], common::TRACKED);

    std::fs::write(fixture.path.join(common::TRACKED), "resolved\n").unwrap();
    let stage = json_in(&fixture.path, ["stage", common::TRACKED]);
    assert_eq!(stage.0, 0, "{}", stage.1);
    let (continue_exit, continue_reply) = json_in(&fixture.path, ["rebase", "continue"]);
    assert_eq!(continue_exit, 0, "{continue_reply}");
    assert_success(&continue_reply, "rebase.continue", "continueNativeRebase");
    let completed_repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(completed_repo.state(), git2::RepositoryState::Clean);
    assert_ne!(completed_repo.head().unwrap().target(), Some(local_tip));
    assert_eq!(std::fs::read_to_string(fixture.path.join(common::TRACKED)).unwrap(), "resolved\n");
}

#[test]
fn branch_remote_delete_batches_guarded_results_and_force() {
    let fixture = common::repository();
    let bare_path = init_bare_remote(fixture.temp.path(), "branch-delete.git");
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    bare.set_head(UNBORN_REMOTE_HEAD).unwrap();
    add_remote(&fixture.repo, "origin", &bare_path);
    let head = fixture.repo.find_commit(fixture.head).unwrap();
    for name in ["landed", "stale", "ahead"] {
        fixture.repo.branch(name, &head, false).unwrap();
        let (exit, reply) = json_in(&fixture.path, ["push", "origin", name]);
        assert_eq!(exit, 0, "{reply}");
    }
    let remote_ahead = commit_in_bare(&bare, "ahead", fixture.head);
    commit_in_bare(&bare, "stale", fixture.head);
    let (exit, reply) = json_in(&fixture.path, ["fetch", "origin"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(fixture.repo.refname_to_id("refs/remotes/origin/ahead").unwrap(), remote_ahead);
    fixture.repo.reference("refs/remotes/origin/stale", fixture.head, true, "fixture").unwrap();
    let population = bare.branches(Some(git2::BranchType::Local)).unwrap().count();
    assert!(population >= 3);
    let (exit, reply) = json_in(
        &fixture.path,
        [
            "branch",
            "delete",
            "--on-remote",
            "origin",
            "--into",
            "HEAD",
            "ahead",
            "missing",
            "stale",
            "landed",
        ],
    );
    assert_ne!(exit, 0, "{reply}");
    let rows = reply["result"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["branchName"], "ahead");
    assert_eq!(rows[0]["error"]["code"], "branch_mutation_refused");
    assert!(rows[1]["error"].is_object());
    assert_eq!(rows[2]["error"]["code"], "remote_branch_delete_refused");
    assert!(rows[3]["outcome"].is_object());
    assert!(bare.find_reference("refs/heads/landed").is_err());
    assert_eq!(bare.branches(Some(git2::BranchType::Local)).unwrap().count(), population - 1);
    let (exit, reply) =
        json_in(&fixture.path, ["branch", "delete", "--on-remote", "origin", "--force", "ahead"]);
    assert_eq!(exit, 0, "{reply}");
    assert!(bare.find_reference("refs/heads/ahead").is_err());
    assert!(bare.find_reference("refs/heads/stale").is_ok());
}

#[test]
fn push_delete_refuses_stale_expected_remote_oid() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "delete-lease-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", &branch]);
    assert_eq!(seed.0, 0, "{}", seed.1);
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let advanced = commit_in_bare(&bare, &branch, fixture.head);

    let (exit, reply) = json_in(
        &fixture.path,
        ["push", "origin", &branch, "--delete", "--expected-remote-oid", &fixture.head.to_string()],
    );
    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "remote_branch_delete_refused", "refused");
    assert_eq!(
        bare.find_reference(&format!("refs/heads/{branch}")).unwrap().target(),
        Some(advanced)
    );
}

#[test]
fn push_delete_removes_a_remote_tag_under_the_expected_value() {
    let fixture = common::repository();
    let head = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.tag_lightweight("v1", head.as_object(), false).unwrap();
    let bare_path = init_bare_remote(fixture.temp.path(), "delete-tag-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", "refs/tags/v1"]);
    assert_eq!(seed.0, 0, "{}", seed.1);
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let delete = ["push", "origin", "refs/tags/v1", "--delete", "--expected-remote-oid"];

    let stale = "1".repeat(40);
    let (exit, reply) = json_in(&fixture.path, delete.into_iter().chain([stale.as_str()]));
    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "remote_branch_delete_refused", "refused");
    assert!(bare.find_reference("refs/tags/v1").is_ok());

    let held = fixture.head.to_string();
    let (exit, reply) = json_in(&fixture.path, delete.into_iter().chain([held.as_str()]));
    assert_eq!(exit, 0, "{reply}");
    assert!(bare.find_reference("refs/tags/v1").is_err());
}

#[cfg(unix)]
#[test]
fn insecure_token_file_refusal_redacts_json_and_stderr() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    const SECRET: &str = "credential-canary-never-print-505";
    let fixture = common::repository();
    fixture.repo.remote("origin", "https://git.example.test/repo.git").unwrap();
    let token = fixture.temp.path().join("token");
    std::fs::write(&token, SECRET).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
    let path = token.to_str().unwrap();
    let (exit, reply) = json_in(&fixture.path, ["fetch", "origin", "--token-file", path]);
    assert_eq!(exit, 4, "{reply}");
    assert_failure(&reply, "credential_file", "refused");
    assert!(!reply.to_string().contains(SECRET));
    let output = common::gv_in(&fixture.path, ["fetch", "origin", "--token-file", path]);
    assert_eq!(output.status.code(), Some(4));
    assert!(!String::from_utf8_lossy(&output.stderr).contains(SECRET));
    assert!(!String::from_utf8_lossy(&output.stdout).contains(SECRET));
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = fixture.temp.path().join("token-link");
    symlink(&token, &link).unwrap();
    let (symlink_exit, symlink_reply) =
        json_in(&fixture.path, ["fetch", "origin", "--token-file", link.to_str().unwrap()]);
    assert_eq!(symlink_exit, 4, "{symlink_reply}");
    assert_failure(&symlink_reply, "credential_file", "refused");
    assert!(!symlink_reply.to_string().contains(SECRET));
}

#[test]
fn push_refspec_refuses_stale_expected_oid_and_non_fast_forward() {
    let fixture = common::repository();
    let source = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "fenced-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let refspec = format!("{source}:release");
    let seeded = json_in(&fixture.path, ["push", "origin", &refspec]);
    assert_eq!(seeded.0, 0, "{}", seeded.1);
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let advanced = commit_in_bare(&bare, "release", fixture.head);
    let (exit, reply) = json_in(
        &fixture.path,
        ["push", "origin", &refspec, "--expected-remote-oid", &fixture.head.to_string()],
    );
    assert_eq!(exit, 5, "{reply}");
    assert_failure(&reply, "push_overwrite_refused", "conflict");
    assert_eq!(bare.find_reference("refs/heads/release").unwrap().target(), Some(advanced));
    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &refspec]);
    assert_eq!(exit, 5, "{reply}");
    assert_failure(&reply, "push_non_fast_forward", "conflict");
    assert_eq!(bare.find_reference("refs/heads/release").unwrap().target(), Some(advanced));
}

#[test]
fn a_full_branch_destination_stays_a_branch_for_a_tag_source() {
    let fixture = common::repository();
    let head = fixture.repo.find_object(fixture.head, None).unwrap();
    let signature = crate::common::signature();
    fixture.repo.tag("v1", &head, &signature, "release", false).unwrap();
    let bare_path = init_bare_remote(fixture.temp.path(), "tag-source-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let (exit, reply) = json_in(&fixture.path, ["push", "origin", "v1:refs/heads/release"]);
    assert_eq!(exit, 0, "{reply}");
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    assert_eq!(bare.find_reference("refs/heads/release").unwrap().target(), Some(fixture.head));
    assert!(bare.find_reference("refs/tags/release").is_err());
}

#[test]
fn push_with_matching_expected_oid_replaces_diverged_remote_branch() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "diverged-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seeded = json_in(&fixture.path, ["push", "origin", &branch]);
    assert_eq!(seeded.0, 0, "{}", seeded.1);

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let advanced = commit_in_bare(&bare, &branch, fixture.head);
    std::fs::write(fixture.path.join("local.txt"), "local\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("local.txt")).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = crate::common::signature();
    let local = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "local", &tree, &[&parent])
        .unwrap();
    assert_ne!(local, advanced);

    let refspec = format!("{}:{branch}", local);
    let (exit, reply) = json_in(
        &fixture.path,
        ["push", "origin", &refspec, "--expected-remote-oid", &advanced.to_string()],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");
    assert_eq!(reply["result"]["data"]["advertisedRemoteOid"], advanced.to_string());
    assert_eq!(reply["result"]["data"]["localOid"], local.to_string());
    assert_eq!(bare.find_reference(&format!("refs/heads/{branch}")).unwrap().target(), Some(local));
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_pull_keeps_staged_content_and_names_a_stash_it_leaves() {
    use crate::remote_repository_settings::{call, fixture};
    const NOTES: &str = "notes.txt";
    let lines = |first: &str, last: &str| format!("{first}\nb\nc\nd\ne\nf\ng\nh\n{last}\n");
    let fixture = fixture().await;
    let repository = &fixture.repository;
    common::configure_identity(&repository.repo);
    let base = common::commit_path(&repository.repo, NOTES, lines("a", "i"), "notes");
    let branch = repository.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(repository.temp.path(), "daemon-pull-remote.git");
    add_remote(&repository.repo, "origin", &bare_path);
    let seed = json_in(&repository.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(seed.0, 0, "{}", seed.1);
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let signature = test_support::signature("Remote fixture", "remote@example.invalid");
    let reference = format!("refs/heads/{branch}");
    let advance = |parent, files: &[(&str, &str)]| {
        commit_child_tree(&bare, Some(&reference), parent, files, "advance", &signature)
    };
    let index_notes = || {
        let mut index = repository.repo.index().unwrap();
        index.read(true).unwrap();
        let entry = index.get_path(Path::new(NOTES), 0).unwrap();
        String::from_utf8(repository.repo.find_blob(entry.id).unwrap().content().to_vec()).unwrap()
    };
    let pull = ["pull", "--policy", "fast-forward-only", "--carry", "--include-untracked"];

    let first = advance(base, &[(NOTES, &lines("remote", "i"))]);
    std::fs::write(repository.path.join(NOTES), lines("a", "staged")).unwrap();
    test_support::stage(&repository.repo, NOTES);
    std::fs::write(repository.path.join(NOTES), lines("a", "unstaged")).unwrap();
    let reply = call(&fixture, false, &pull).await;
    assert_eq!(reply["status"], "success", "{reply}");
    assert_eq!(index_notes(), lines("remote", "staged"), "{reply}");
    let worktree = std::fs::read_to_string(repository.path.join(NOTES)).unwrap();
    assert_eq!(worktree, lines("remote", "unstaged"));

    advance(first, &[("advance.txt", "advanced\n")]);
    std::fs::write(repository.path.join("advance.txt"), "local change\n").unwrap();
    let reply = call(&fixture, true, &pull).await;
    assert_eq!(reply["code"], "switch_mutation_refused", "{reply}");
    assert_eq!(repository.repo.head().unwrap().target(), Some(first), "{reply}");
    let untracked = std::fs::read_to_string(repository.path.join("advance.txt")).unwrap();
    assert_eq!(untracked, "local change\n", "{reply}");
    assert!(repository.repo.refname_to_id("refs/stash").is_err(), "{reply}");

    let reply = call(&fixture, false, &pull).await;
    assert_eq!(reply["code"], "switch_mutation_refused", "{reply}");
    assert_eq!(repository.repo.head().unwrap().target(), Some(first), "{reply}");
    assert!(repository.repo.refname_to_id("refs/stash").is_err(), "{reply}");

    let stashing = ["pull", "--policy", "fast-forward-only", "--stash", "--include-untracked"];
    let reply = call(&fixture, false, &stashing).await;
    let stash = repository.repo.refname_to_id("refs/stash");
    let stash = stash.unwrap_or_else(|error| panic!("{error}: {reply}")).to_string();
    assert!(reply.to_string().contains(&stash), "{reply}");
}
