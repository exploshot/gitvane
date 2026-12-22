use crate::common;

use clap::{CommandFactory, Parser};
use common::{assert_failure, assert_success, json_in};
use gitvane_cli::reply::{EXIT_CONFLICT, EXIT_CREDENTIAL, EXIT_REFUSED, Failure, Output, Reply};
use gitvane_cli::{Cli, commands::Command};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure, RpcFailureCode,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use workspace_runtime::transport::TransportResult;

const UNBORN_REMOTE_HEAD: &str = "refs/heads/remote-default";
const STALE_REMOTE_BRANCH: &str = "stale-feature";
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

#[test]
fn missing_credential_uses_exit_code_seven() {
    let failure = Failure::Local(shared_errors::Error::MissingCredential {
        host: "example.test".to_owned(),
        username: None,
    });
    assert_eq!(failure.code(), "missing_credential");
    assert_eq!(failure.exit_code(), EXIT_CREDENTIAL);
}

#[cfg(unix)]
#[tokio::test]
async fn local_success_retains_store_warning_in_transport_response() {
    use git_engine::CredentialSource;

    let script = "#!/bin/sh\nif [ \"$1\" = get ]; then printf 'username=fixture-user\\npassword=secret\\n'; elif [ \"$1\" = store ]; then sleep 6; fi\n";
    let (_temp, _environment, source) = credential_source_fixture(script);
    assert!(matches!(
        source.credential(&fixture_credential_request()).unwrap(),
        git_engine::GitCredential::UserPassPlaintext { .. }
    ));
    source.authenticated();
    let result = TransportResult::Fetch(shared_types::FetchOutcome {
        remote_name: "origin".to_owned(),
        updates: Vec::new(),
    });
    let response = gitvane_cli::target::settle_transport_result(source, Ok(result)).await.unwrap();
    assert!(response.warning.is_some());
}

#[test]
fn helper_store_warning_is_in_success_result() {
    let result = TransportResult::Fetch(shared_types::FetchOutcome {
        remote_name: "origin".to_owned(),
        updates: Vec::new(),
    });
    let output = Output::new("fetch", &result, String::new())
        .unwrap()
        .with_warning(Some("helper store failed".to_owned()));
    let reply = Reply::from_output(&output);
    let json = serde_json::to_value(reply).unwrap();
    assert_eq!(json["status"], "success");
    assert_eq!(json["warning"], "helper store failed");
    assert_eq!(json["result"]["operation"], "fetch");
    assert!(serde_json::from_value::<TransportResult>(json["result"].clone()).is_ok());
}

#[test]
fn warning_survives_a_non_object_success_result() {
    let output = Output::new("fixture", &42, String::new())
        .unwrap()
        .with_warning(Some("helper store failed".to_owned()));
    let json = serde_json::to_value(Reply::from_output(&output)).unwrap();
    assert_eq!(json["result"], 42);
    assert_eq!(json["warning"], "helper store failed");
}

#[test]
fn helper_erase_warning_preserves_authentication_failure() {
    let failure = Failure::LocalWithWarning {
        error: Box::new(shared_errors::Error::Authentication {
            host: "example.test".to_owned(),
            username: None,
        }),
        warning: "helper erase failed".to_owned(),
    };
    let json = serde_json::to_value(Reply::failure(&failure)).unwrap();
    assert_eq!(failure.exit_code(), EXIT_CREDENTIAL);
    assert_eq!(json["code"], "authentication");
    assert_eq!(json["warning"], "helper erase failed");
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
    let parent_commit = bare.find_commit(parent).unwrap();
    let parent_tree = parent_commit.tree().unwrap();
    let mut builder = bare.treebuilder(Some(&parent_tree)).unwrap();
    let blob = bare.blob(b"advanced\n").unwrap();
    builder.insert("advance.txt", blob, 0o100644).unwrap();
    let tree = bare.find_tree(builder.write().unwrap()).unwrap();
    let signature = git2::Signature::now("Remote fixture", "remote@example.invalid").unwrap();
    bare.commit(
        Some(&format!("refs/heads/{branch}")),
        &signature,
        &signature,
        "advance",
        &tree,
        &[&parent_commit],
    )
    .unwrap()
}

#[test]
fn push_accepts_a_revision_expression_under_local_heads() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "push-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);

    let refspec = format!("refs/heads/{branch}~0:published");
    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &refspec]);
    assert_eq!(exit, 0, "{reply}");

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let published = bare.find_reference("refs/heads/published").unwrap();
    assert_eq!(published.target(), Some(fixture.head));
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
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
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
fn push_tag_with_set_upstream_publishes_the_tag_and_sets_no_upstream() {
    let fixture = common::repository();
    let bare_path = init_bare_remote(fixture.temp.path(), "upstream-tag-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.tag_lightweight("tag-upstream", commit.as_object(), false).unwrap();

    let (exit, reply) =
        json_in(&fixture.path, ["push", "origin", "tag-upstream", "--set-upstream"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");
    let outcome = &reply["result"]["data"];
    assert_eq!(outcome["remoteName"], "origin");
    assert_eq!(outcome["branchName"], "tag-upstream");

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let published = bare.find_reference("refs/tags/tag-upstream").unwrap();
    assert_eq!(published.target(), Some(fixture.head));

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_reference("refs/remotes/origin/tag-upstream").is_err());
    assert!(repo.find_branch("tag-upstream", git2::BranchType::Local).is_err());
}

#[test]
fn push_with_set_upstream_populates_tracking_ref_and_upstream_config() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "upstream-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);

    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let tracking = repo
        .find_reference(&format!("refs/remotes/origin/{branch}"))
        .unwrap_or_else(|error| panic!("expected populated tracking ref: {error}"));
    assert_eq!(tracking.target(), Some(fixture.head));
    let local = repo.find_branch(&branch, git2::BranchType::Local).unwrap();
    let upstream = local.upstream().unwrap_or_else(|error| panic!("expected upstream: {error}"));
    assert_eq!(upstream.get().name().unwrap(), format!("refs/remotes/origin/{branch}"));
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
fn push_set_upstream_resolves_the_remote_from_branch_configuration() {
    let fixture = common::repository();
    let fork_path = init_bare_remote(fixture.temp.path(), "resolved-fork.git");
    add_remote(&fixture.repo, "fork", &fork_path);
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .reference("refs/remotes/fork/feat", fixture.head, true, "tracking fixture")
        .unwrap();
    let mut branch = fixture.repo.branch("feat", &commit, false).unwrap();
    branch.set_upstream(Some("fork/feat")).unwrap();
    fixture.repo.set_head("refs/heads/feat").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["push", "--set-upstream"]);
    assert_eq!(exit, 0, "{reply}");
    let fork = git2::Repository::open_bare(&fork_path).unwrap();
    assert_eq!(fork.find_reference("refs/heads/feat").unwrap().target(), Some(fixture.head));
    let local = fixture.repo.find_branch("feat", git2::BranchType::Local).unwrap();
    let upstream = local.upstream().unwrap();
    assert_eq!(upstream.get().name().unwrap(), "refs/remotes/fork/feat");
}

#[test]
fn push_set_upstream_keeps_the_upstream_target_under_push_default_upstream() {
    let fixture = common::repository();
    let bare_path = init_bare_remote(fixture.temp.path(), "kept-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .reference("refs/remotes/origin/main", fixture.head, true, "tracking fixture")
        .unwrap();
    let mut branch = fixture.repo.branch("ci/kept", &commit, false).unwrap();
    branch.set_upstream(Some("origin/main")).unwrap();
    fixture.repo.set_head("refs/heads/ci/kept").unwrap();
    fixture.repo.config().unwrap().set_str("push.default", "upstream").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["push", "--set-upstream"]);
    assert_eq!(exit, 0, "{reply}");
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    assert_eq!(bare.find_reference("refs/heads/main").unwrap().target(), Some(fixture.head));
    assert!(bare.find_reference("refs/heads/ci/kept").is_err());
    let local = fixture.repo.find_branch("ci/kept", git2::BranchType::Local).unwrap();
    let upstream = local.upstream().unwrap();
    assert_eq!(upstream.get().name().unwrap(), "refs/remotes/origin/main");
}

#[test]
fn push_set_upstream_refuses_push_default_nothing_and_unknown_values() {
    let fixture = common::repository();
    let bare_path = init_bare_remote(fixture.temp.path(), "refused-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .reference("refs/remotes/origin/main", fixture.head, true, "tracking fixture")
        .unwrap();
    let mut branch = fixture.repo.branch("ci/refused", &commit, false).unwrap();
    branch.set_upstream(Some("origin/main")).unwrap();
    fixture.repo.set_head("refs/heads/ci/refused").unwrap();
    let bare = git2::Repository::open_bare(&bare_path).unwrap();

    for value in ["nothing", "bogus"] {
        fixture.repo.config().unwrap().set_str("push.default", value).unwrap();
        let (exit, reply) = json_in(&fixture.path, ["push", "--set-upstream"]);
        assert_ne!(exit, 0, "{value}: {reply}");
        assert!(bare.find_reference("refs/heads/ci/refused").is_err());
    }
}

#[test]
fn push_set_upstream_with_an_explicit_remote_ignores_a_local_branch_upstream() {
    let fixture = common::repository();
    let bare_path = init_bare_remote(fixture.temp.path(), "local-upstream-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    let base = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let mut branch = fixture.repo.branch("ci/local-upstream", &commit, false).unwrap();
    branch.set_upstream(Some(&base)).unwrap();
    fixture.repo.set_head("refs/heads/ci/local-upstream").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["push", "origin", "--set-upstream"]);
    assert_eq!(exit, 0, "{reply}");
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let published = bare.find_reference("refs/heads/ci/local-upstream").unwrap();
    assert_eq!(published.target(), Some(fixture.head));
    let local = fixture.repo.find_branch("ci/local-upstream", git2::BranchType::Local).unwrap();
    let upstream = local.upstream().unwrap();
    assert_eq!(upstream.get().name().unwrap(), "refs/remotes/origin/ci/local-upstream");
}

#[test]
fn push_set_upstream_normalizes_a_fully_qualified_branch_destination() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "qualified-upstream-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let refspec = format!("{branch}:refs/heads/{branch}");

    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &refspec, "--set-upstream"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");
    assert_eq!(reply["result"]["data"]["branchName"], branch);

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let tracking = repo.find_reference(&format!("refs/remotes/origin/{branch}")).unwrap();
    assert_eq!(tracking.target(), Some(fixture.head));
    let config = repo.config().unwrap();
    assert_eq!(
        config.get_string(&format!("branch.{branch}.merge")).unwrap(),
        format!("refs/heads/{branch}")
    );
}

#[test]
fn push_set_upstream_normalizes_a_fully_qualified_source_branch() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "qualified-source-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let refspec = format!("refs/heads/{branch}:release");

    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &refspec, "--set-upstream"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let tracking = repo.find_reference("refs/remotes/origin/release").unwrap();
    assert_eq!(tracking.target(), Some(fixture.head));
    let local = repo.find_branch(&branch, git2::BranchType::Local).unwrap();
    let upstream = local.upstream().unwrap();
    assert_eq!(upstream.get().name().unwrap(), "refs/remotes/origin/release");
}

#[test]
fn push_refspec_rejects_non_branch_reference_destinations() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();

    for destination in ["refs/tags/x", "refs/remotes/origin/x"] {
        let refspec = format!("{branch}:{destination}");
        let (exit, reply) = json_in(&fixture.path, ["push", "origin", &refspec]);
        assert_eq!(exit, 2, "{reply}");
        assert_failure(&reply, "validation", "invalid_input");
    }
}

#[test]
fn push_fetch_failure_is_a_success_with_upstream_advisory() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "push-fetch-advisory.git");
    let missing_path = fixture.temp.path().join("missing-fetch-remote.git");
    add_remote(&fixture.repo, "origin", &missing_path);
    fixture.repo.remote_set_pushurl("origin", Some(bare_path.to_str().unwrap())).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");
    assert!(reply["warning"].as_str().unwrap().contains("fetch"), "{reply}");
    assert_eq!(reply["result"]["data"]["branchName"], branch);
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    assert_eq!(bare.refname_to_id(&format!("refs/heads/{branch}")).unwrap(), fixture.head);
    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(repo.refname_to_id(&format!("refs/remotes/origin/{branch}")).unwrap(), fixture.head);

    let stock = ProcessCommand::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["push", "--set-upstream", "origin", &branch])
        .output()
        .unwrap();
    assert_eq!(stock.status.code(), Some(0), "{}", String::from_utf8_lossy(&stock.stderr));
}

#[test]
fn push_reports_completed_remote_update_when_upstream_config_fails() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "upstream-config-fails.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    std::fs::write(fixture.repo.path().join("config.lock"), "locked").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_ne!(exit, 0, "{reply}");
    assert_eq!(reply["status"], "failure", "{reply}");
    assert_eq!(reply["command"], "push", "{reply}");
    assert_eq!(reply["result"]["data"]["branchName"], branch);
    assert!(reply["code"].as_str().is_some(), "{reply}");
    assert!(reply["message"].as_str().unwrap().contains("upstream"), "{reply}");

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    assert_eq!(
        bare.find_reference(&format!("refs/heads/{branch}")).unwrap().target(),
        Some(fixture.head)
    );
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
        let mut stock_command = ProcessCommand::new("git");
        stock_command.arg("-C").arg(&stock_path).args(["fetch", "origin"]);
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
fn fetch_respects_configured_refspec_and_tag_policy_like_git() {
    const SIDE_TRACKING: &str = "refs/remotes/origin/side";
    const TAG: &str = "refs/tags/release";
    const TAG_NAME: &str = "release";
    const SIDE_TAG: &str = "refs/tags/side-release";
    const SIDE_TAG_NAME: &str = "side-release";
    const TAG_MESSAGE: &str = "release tag";
    const FETCH_REFSPEC_KEY: &str = "remote.origin.fetch";
    const TAG_OPT_KEY: &str = "remote.origin.tagOpt";
    const NO_TAGS: &str = "--no-tags";
    const ALL_TAGS: &str = "--tags";
    let scenarios = [(None, false), (None, true), (Some(NO_TAGS), false), (Some(ALL_TAGS), true)];
    for (tag_opt, no_tags) in scenarios {
        let gv = common::repository();
        let branch = gv.repo.head().unwrap().shorthand().unwrap().to_owned();
        let bare_path = init_bare_remote(gv.temp.path(), "fetch-policy.git");
        add_remote(&gv.repo, "origin", &bare_path);
        let seeded = json_in(&gv.path, ["push", "origin", &branch]);
        assert_eq!(seeded.0, 0, "{}", seeded.1);
        let bare = git2::Repository::open_bare(&bare_path).unwrap();
        bare.reference_symbolic("HEAD", &format!("refs/heads/{branch}"), true, "fixture").unwrap();
        let stock_path = gv.temp.path().join("stock-git");
        let stock = git2::Repository::clone(bare_path.to_str().unwrap(), &stock_path).unwrap();
        let advanced = commit_in_bare(&bare, &branch, gv.head);
        let side_parent = bare.find_commit(gv.head).unwrap();
        let side_tree = side_parent.tree().unwrap();
        let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
        let side = bare
            .commit(
                Some("refs/heads/side"),
                &signature,
                &signature,
                "side advance",
                &side_tree,
                &[&side_parent],
            )
            .unwrap();
        let object = bare.find_object(advanced, None).unwrap();
        let side_object = bare.find_object(side, None).unwrap();
        bare.tag(TAG_NAME, &object, &signature, TAG_MESSAGE, false).unwrap();
        bare.tag(SIDE_TAG_NAME, &side_object, &signature, TAG_MESSAGE, false).unwrap();
        let narrow = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
        for repo in [&gv.repo, &stock] {
            let mut config = repo.config().unwrap();
            config.remove_multivar(FETCH_REFSPEC_KEY, ".*").unwrap();
            config.set_str(FETCH_REFSPEC_KEY, &narrow).unwrap();
            if let Some(tag_opt) = tag_opt {
                config.set_str(TAG_OPT_KEY, tag_opt).unwrap();
            }
        }
        let mut stock_command = ProcessCommand::new("git");
        stock_command.arg("-C").arg(&stock_path).args(["fetch", "origin"]);
        let mut gv_command = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"));
        gv_command.arg("--repo").arg(&gv.path).args(["fetch", "origin", "--json"]);
        if no_tags {
            stock_command.arg(NO_TAGS);
            gv_command.arg(NO_TAGS);
        }
        let stock_output = stock_command.output().unwrap();
        let gv_output = gv_command.output().unwrap();
        assert!(stock_output.status.success(), "{stock_output:?}");
        assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
        let tracking = format!("refs/remotes/origin/{branch}");
        assert_eq!(stock.find_reference(&tracking).unwrap().target(), Some(advanced));
        assert_eq!(gv.repo.find_reference(&tracking).unwrap().target(), Some(advanced));
        assert_eq!(
            gv.repo.find_reference(SIDE_TRACKING).is_ok(),
            stock.find_reference(SIDE_TRACKING).is_ok()
        );
        assert_eq!(gv.repo.find_reference(TAG).is_ok(), stock.find_reference(TAG).is_ok());
        assert_eq!(
            gv.repo.find_reference(SIDE_TAG).is_ok(),
            stock.find_reference(SIDE_TAG).is_ok()
        );
    }
}

#[test]
fn fetch_configured_notes_refspec_matches_git() {
    const NOTES: &str = "refs/notes/commits";
    const NOTES_REFSPEC: &str = "+refs/notes/*:refs/notes/*";
    const FETCH_REFSPEC_KEY: &str = "remote.origin.fetch";
    let gv = common::repository();
    let branch = gv.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(gv.temp.path(), "notes-refspec.git");
    add_remote(&gv.repo, "origin", &bare_path);
    let seeded = json_in(&gv.path, ["push", "origin", &branch]);
    assert_eq!(seeded.0, 0, "{}", seeded.1);
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    bare.reference_symbolic("HEAD", &format!("refs/heads/{branch}"), true, "fixture").unwrap();
    bare.reference(NOTES, gv.head, true, "fixture").unwrap();
    let stock_path = gv.temp.path().join("stock-notes");
    let stock = git2::Repository::clone(bare_path.to_str().unwrap(), &stock_path).unwrap();
    for repository in [&gv.repo, &stock] {
        let mut config = repository.config().unwrap();
        config.set_multivar(FETCH_REFSPEC_KEY, "^$", NOTES_REFSPEC).unwrap();
    }
    let stock_output = ProcessCommand::new("git")
        .arg("-C")
        .arg(&stock_path)
        .args(["fetch", "origin"])
        .output()
        .unwrap();
    let gv_output = common::gv_in(&gv.path, ["fetch", "origin"]);
    assert!(stock_output.status.success(), "{stock_output:?}");
    assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
    assert_eq!(stock.refname_to_id(NOTES).unwrap(), gv.head);
    assert_eq!(gv.repo.refname_to_id(NOTES).unwrap(), stock.refname_to_id(NOTES).unwrap());
}

#[cfg(unix)]
#[test]
fn fetch_with_negative_refspec_matches_git() {
    const FETCH_REFSPEC_KEY: &str = "remote.origin.fetch";
    const PRIVATE_BRANCH: &str = "private";
    let gv = common::repository();
    let branch = gv.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(gv.temp.path(), "negative-refspec.git");
    add_remote(&gv.repo, "origin", &bare_path);
    let seeded = json_in(&gv.path, ["push", "origin", &branch]);
    assert_eq!(seeded.0, 0, "{}", seeded.1);
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    bare.reference_symbolic("HEAD", &format!("refs/heads/{branch}"), true, "fixture").unwrap();
    let stock_path = gv.temp.path().join("stock-negative");
    let stock = git2::Repository::clone(bare_path.to_str().unwrap(), &stock_path).unwrap();
    let private_ref = format!("refs/heads/{PRIVATE_BRANCH}");
    bare.reference(&private_ref, gv.head, true, "fixture").unwrap();
    let advanced = commit_in_bare(&bare, &branch, gv.head);
    let positive = "+refs/heads/*:refs/remotes/origin/*";
    let negative = "^refs/heads/private";
    for repository in [&gv.repo, &stock] {
        let mut config = repository.config().unwrap();
        config.remove_multivar(FETCH_REFSPEC_KEY, ".*").unwrap();
        config.set_multivar(FETCH_REFSPEC_KEY, "^$", positive).unwrap();
        config.set_multivar(FETCH_REFSPEC_KEY, "^$", negative).unwrap();
    }
    let stock_output = ProcessCommand::new("git")
        .arg("-C")
        .arg(&stock_path)
        .args(["fetch", "origin"])
        .output()
        .unwrap();
    let gv_output = common::gv_in(&gv.path, ["fetch", "origin"]);
    assert!(stock_output.status.success(), "{stock_output:?}");
    assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
    let tracking = format!("refs/remotes/origin/{branch}");
    assert_eq!(stock.find_reference(&tracking).unwrap().target(), Some(advanced));
    assert_eq!(gv.repo.find_reference(&tracking).unwrap().target(), Some(advanced));
    let private_tracking = format!("refs/remotes/origin/{PRIVATE_BRANCH}");
    assert!(stock.find_reference(&private_tracking).is_err());
    assert!(gv.repo.find_reference(&private_tracking).is_err());
}

#[test]
fn fetch_token_flags_match_git_for_local_path_and_file_url_remotes() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let scenarios = [(false, false), (false, true), (true, false), (true, true)];
    for (file_url, file_token) in scenarios {
        let fixture = common::repository();
        let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
        let bare_path = init_bare_remote(fixture.temp.path(), "fetch-token-remote.git");
        let remote_url = if file_url {
            format!("file://{}", bare_path.display())
        } else {
            bare_path.display().to_string()
        };
        fixture.repo.remote("origin", &remote_url).unwrap();
        let seeded = json_in(&fixture.path, ["push", "origin", &branch]);
        assert_eq!(seeded.0, 0, "{}", seeded.1);

        let bare = git2::Repository::open_bare(&bare_path).unwrap();
        bare.reference_symbolic("HEAD", &format!("refs/heads/{branch}"), true, "fixture").unwrap();
        let comparison_path = fixture.temp.path().join("stock-git");
        let comparison =
            git2::Repository::clone(bare_path.to_str().unwrap(), &comparison_path).unwrap();
        comparison.remote_set_url("origin", &remote_url).unwrap();
        let advanced = commit_in_bare(&bare, &branch, fixture.head);

        let stock = ProcessCommand::new("git")
            .arg("-C")
            .arg(comparison_path)
            .args(["fetch", "origin"])
            .output()
            .unwrap();
        assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));

        let mut gv = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"));
        gv.args(["fetch", "origin", "--repo"]).arg(&fixture.path).arg("--json");
        if file_token {
            let token_path = fixture.temp.path().join("token");
            let mut token = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&token_path)
                .unwrap();
            token.write_all(b"local-transport-token").unwrap();
            gv.arg("--token-file").arg(token_path);
        } else {
            gv.args(["--token-env", "GV_LOCAL_FETCH_TOKEN"])
                .env("GV_LOCAL_FETCH_TOKEN", "local-transport-token");
        }
        let output = gv.output().unwrap();
        assert_eq!(output.status.code(), stock.status.code());
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_success(&reply, "fetch", "fetch");

        let tracking_ref = format!("refs/remotes/origin/{branch}");
        let stock_oid = comparison.find_reference(&tracking_ref).unwrap().target();
        let gv_oid = fixture.repo.find_reference(&tracking_ref).unwrap().target();
        assert_eq!(stock_oid, Some(advanced));
        assert_eq!(gv_oid, stock_oid);
    }
}

#[test]
fn caller_only_remote_with_token_matches_git_fetch() {
    const CALLER: &str = "caller";
    const URL_KEY: &str = "remote.caller.url";
    const FETCH_KEY: &str = "remote.caller.fetch";
    const TOKEN_KEY: &str = "GV_CALLER_FETCH_TOKEN";
    for file_url in [false, true] {
        let fixture = common::repository();
        let bare_path = fixture.temp.path().join("caller-token.git");
        let mut builder = git2::build::RepoBuilder::new();
        builder.bare(true).clone(fixture.path.to_str().unwrap(), &bare_path).unwrap();
        let remote_url = if file_url {
            format!("file://{}", bare_path.display())
        } else {
            bare_path.display().to_string()
        };
        let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
        let mapping = format!("+refs/heads/{branch}:refs/remotes/caller/{branch}");
        let tracking = format!("refs/remotes/caller/{branch}");
        let mut stock = ProcessCommand::new("git");
        stock
            .arg("-C")
            .arg(&fixture.path)
            .args(["fetch", CALLER])
            .env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", URL_KEY)
            .env("GIT_CONFIG_VALUE_0", &remote_url)
            .env("GIT_CONFIG_KEY_1", FETCH_KEY)
            .env("GIT_CONFIG_VALUE_1", &mapping);
        let stock_output = stock.output().unwrap();
        assert!(stock_output.status.success(), "{stock_output:?}");
        fixture.repo.find_reference(&tracking).unwrap().delete().unwrap();
        let mut gv = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"));
        gv.args(["--repo", fixture.path.to_str().unwrap(), "--json", "fetch", CALLER])
            .args(["--token-env", TOKEN_KEY])
            .env(TOKEN_KEY, "local-transport-token")
            .env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", URL_KEY)
            .env("GIT_CONFIG_VALUE_0", &remote_url)
            .env("GIT_CONFIG_KEY_1", FETCH_KEY)
            .env("GIT_CONFIG_VALUE_1", &mapping);
        let output = gv.output().unwrap();
        assert_eq!(output.status.code(), stock_output.status.code(), "{output:?}");
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_success(&reply, "fetch", "fetch");
        assert_eq!(fixture.repo.refname_to_id(&tracking).unwrap(), fixture.head);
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
fn pull_without_policy_matches_git_for_current_and_fast_forward_upstreams() {
    for advance_remote in [false, true] {
        let fixture = common::repository();
        let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
        let bare_path = init_bare_remote(fixture.temp.path(), "pull-no-policy.git");
        add_remote(&fixture.repo, "origin", &bare_path);
        let seeded = json_in(&fixture.path, ["push", "origin", &branch, "--set-upstream"]);
        assert_eq!(seeded.0, 0, "{}", seeded.1);
        let bare = git2::Repository::open_bare(&bare_path).unwrap();
        bare.reference_symbolic("HEAD", &format!("refs/heads/{branch}"), true, "fixture").unwrap();
        let stock_path = fixture.temp.path().join("stock-no-policy");
        let stock = git2::Repository::clone(bare_path.to_str().unwrap(), &stock_path).unwrap();
        let expected = if advance_remote {
            commit_in_bare(&bare, &branch, fixture.head)
        } else {
            fixture.head
        };
        let global_config = fixture.temp.path().join("empty-global-config");
        std::fs::write(&global_config, "").unwrap();
        let stock_output = ProcessCommand::new("git")
            .arg("-C")
            .arg(&stock_path)
            .arg("pull")
            .env("GIT_CONFIG_GLOBAL", &global_config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(stock_output.status.success(), "{stock_output:?}");
        let (exit, reply) = pull_without_policy_in(&fixture.path, &global_config);
        assert_eq!(exit, stock_output.status.code().unwrap(), "{reply}");
        assert_success(&reply, "pull", "pull");
        let expected_status = if advance_remote { "fastForwarded" } else { "upToDate" };
        assert_eq!(reply["result"]["data"]["status"], expected_status);
        assert_eq!(fixture.repo.head().unwrap().target(), Some(expected));
        assert_eq!(fixture.repo.head().unwrap().target(), stock.head().unwrap().target());
        let tracking_ref = format!("refs/remotes/origin/{branch}");
        assert_eq!(fixture.repo.find_reference(&tracking_ref).unwrap().target(), Some(expected));
    }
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
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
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
fn pull_without_policy_uses_explicit_merge_config_like_git() {
    for branch_override in [false, true] {
        let gv = common::repository();
        let branch = gv.repo.head().unwrap().shorthand().unwrap().to_owned();
        let bare_path = init_bare_remote(gv.temp.path(), "pull-merge-config.git");
        add_remote(&gv.repo, "origin", &bare_path);
        let seeded = json_in(&gv.path, ["push", "origin", &branch, "--set-upstream"]);
        assert_eq!(seeded.0, 0, "{}", seeded.1);
        let bare = git2::Repository::open_bare(&bare_path).unwrap();
        bare.reference_symbolic("HEAD", &format!("refs/heads/{branch}"), true, "fixture").unwrap();
        let stock_path = gv.temp.path().join("stock-merge-config");
        let stock = git2::Repository::clone(bare_path.to_str().unwrap(), &stock_path).unwrap();
        for repository in [&gv.repo, &stock] {
            let mut config = repository.config().unwrap();
            if branch_override {
                config.set_bool("pull.rebase", true).unwrap();
                config.set_bool(&format!("branch.{branch}.rebase"), false).unwrap();
            } else {
                config.set_bool("pull.rebase", false).unwrap();
            }
        }
        let advanced = commit_in_bare(&bare, &branch, gv.head);
        let stock_output =
            ProcessCommand::new("git").arg("-C").arg(&stock_path).arg("pull").output().unwrap();
        let gv_output = common::gv_in(&gv.path, ["pull"]);
        assert!(stock_output.status.success(), "{stock_output:?}");
        assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
        assert_eq!(stock.head().unwrap().target(), Some(advanced));
        assert_eq!(gv.repo.head().unwrap().target(), stock.head().unwrap().target());
    }
}

#[test]
fn pull_without_policy_honors_pull_ff_false_like_git() {
    const PULL_FF_KEY: &str = "pull.ff";
    const PULL_FF_DISABLED: &str = "false";
    const LOCAL_FILE: &str = "local-pull-ff-false.txt";
    const LOCAL_CONTENT: &str = "local change\n";
    const LOCAL_MESSAGE: &str = "local change";
    let gv = common::repository();
    let branch = gv.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(gv.temp.path(), "pull-ff-false.git");
    add_remote(&gv.repo, "origin", &bare_path);
    let seeded = json_in(&gv.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(seeded.0, 0, "{}", seeded.1);
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    bare.reference_symbolic("HEAD", &format!("refs/heads/{branch}"), true, "fixture").unwrap();
    let stock_path = gv.temp.path().join("stock-pull-ff-false");
    let stock = git2::Repository::clone(bare_path.to_str().unwrap(), &stock_path).unwrap();
    for repository in [&gv.repo, &stock] {
        let mut config = repository.config().unwrap();
        config.set_str(PULL_FF_KEY, PULL_FF_DISABLED).unwrap();
        config.set_str("user.name", common::AUTHOR).unwrap();
        config.set_str("user.email", common::EMAIL).unwrap();
        let parent = repository.head().unwrap().peel_to_commit().unwrap();
        std::fs::write(repository.workdir().unwrap().join(LOCAL_FILE), LOCAL_CONTENT).unwrap();
        let mut index = repository.index().unwrap();
        index.read(true).unwrap();
        index.add_path(Path::new(LOCAL_FILE)).unwrap();
        index.write().unwrap();
        let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
        let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
        repository
            .commit(Some("HEAD"), &signature, &signature, LOCAL_MESSAGE, &tree, &[&parent])
            .unwrap();
    }
    let advanced = commit_in_bare(&bare, &branch, gv.head);
    let stock_output =
        ProcessCommand::new("git").arg("-C").arg(&stock_path).arg("pull").output().unwrap();
    let gv_output = common::gv_in(&gv.path, ["pull"]);
    assert!(stock_output.status.success(), "{stock_output:?}");
    assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
    let stock_head = stock.head().unwrap().peel_to_commit().unwrap();
    let gv_head = gv.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(stock_head.parent_count(), 2);
    assert_eq!(gv_head.parent_count(), stock_head.parent_count());
    assert_eq!(stock_head.parent_id(1).unwrap(), advanced);
    assert_eq!(gv_head.parent_id(1).unwrap(), advanced);
    assert_eq!(gv_head.tree_id(), stock_head.tree_id());
}

#[test]
fn clean_pull_rebase_matches_git_refs_and_exit_status() {
    let gv = common::repository();
    let branch = gv.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(gv.temp.path(), "pull-clean-rebase.git");
    add_remote(&gv.repo, "origin", &bare_path);
    let seeded = json_in(&gv.path, ["push", "origin", &branch, "--set-upstream"]);
    assert_eq!(seeded.0, 0, "{}", seeded.1);

    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    bare.reference_symbolic("HEAD", &format!("refs/heads/{branch}"), true, "fixture").unwrap();
    let stock_path = gv.temp.path().join("stock-git");
    let stock = git2::Repository::clone(bare_path.to_str().unwrap(), &stock_path).unwrap();
    for repository in [&gv.repo, &stock] {
        let mut config = repository.config().unwrap();
        config.set_bool("pull.rebase", false).unwrap();
        config.set_bool(&format!("branch.{branch}.rebase"), true).unwrap();
    }
    stock.find_reference("refs/remotes/origin/HEAD").unwrap().delete().unwrap();
    for (repository, path) in [(&gv.repo, &gv.path), (&stock, &stock_path)] {
        let mut config = repository.config().unwrap();
        config.set_str("user.name", common::AUTHOR).unwrap();
        config.set_str("user.email", common::EMAIL).unwrap();
        drop(config);
        std::fs::write(path.join(common::TRACKED), "local change\n").unwrap();
        let mut index = repository.index().unwrap();
        index.add_path(Path::new(common::TRACKED)).unwrap();
        index.write().unwrap();
        let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
        let parent = repository.head().unwrap().peel_to_commit().unwrap();
        let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
        repository
            .commit(Some("HEAD"), &signature, &signature, "local change", &tree, &[&parent])
            .unwrap();
    }

    commit_in_bare(&bare, &branch, gv.head);
    let stock_output =
        ProcessCommand::new("git").arg("-C").arg(&stock_path).args(["pull"]).output().unwrap();
    let gv_output = common::gv_in(&gv.path, ["pull"]);
    assert!(stock_output.status.success(), "{}", String::from_utf8_lossy(&stock_output.stderr));
    assert_eq!(gv_output.status.code(), stock_output.status.code());
    let stock_refs = ProcessCommand::new("git")
        .arg("-C")
        .arg(&stock_path)
        .args(["for-each-ref", "--format=%(refname)"])
        .output()
        .unwrap();
    let gv_refs = ProcessCommand::new("git")
        .arg("-C")
        .arg(&gv.path)
        .args(["for-each-ref", "--format=%(refname)"])
        .output()
        .unwrap();
    assert!(stock_refs.status.success());
    assert!(gv_refs.status.success());
    assert!(!stock_refs.stdout.is_empty());
    assert_eq!(gv_refs.stdout, stock_refs.stdout);
    let recovery_refs = gv
        .repo
        .references_glob("refs/ngg/rebase/*/*")
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(recovery_refs.is_empty());
}

#[test]
fn pull_without_upstream_refuses_with_nonzero_exit() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["pull", "--policy", "fast-forward-only"]);
    assert_eq!(exit, i32::from(EXIT_REFUSED), "{reply}");
    assert_eq!(reply["status"], "failure", "{reply}");
    assert_eq!(reply["code"], "incomplete_outcome", "{reply}");
    assert_eq!(reply["class"], "refused", "{reply}");
    assert_eq!(reply["command"], "pull", "{reply}");
    assert_eq!(reply["result"]["operation"], "pull", "{reply}");
    assert_eq!(reply["result"]["data"]["status"], "refused");
    assert_eq!(reply["result"]["data"]["refusalReason"], "missingUpstream");
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));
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
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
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
    let stock =
        ProcessCommand::new("git").arg("-C").arg(&fixture.path).args(["pull"]).output().unwrap();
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
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    drop(config);

    std::fs::write(fixture.path.join(common::TRACKED), "local change\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let local_tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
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

    let stock = ProcessCommand::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["pull", "--rebase"])
        .output()
        .unwrap();
    assert_eq!(stock.status.code(), Some(GIT_PULL_REBASE_CONFLICT_EXIT));
    assert!(fixture.repo.state() != git2::RepositoryState::Clean);
    let abort = ProcessCommand::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["rebase", "--abort"])
        .output()
        .unwrap();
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
fn push_delete_removes_the_remote_branch() {
    let fixture = common::repository();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "delete-remote.git");
    git2::Repository::open_bare(&bare_path).unwrap().set_head(UNBORN_REMOTE_HEAD).unwrap();
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", &branch]);
    assert_eq!(seed.0, 0, "{}", seed.1);
    let stock = std::process::Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["push", "--delete", "origin", &branch])
        .output()
        .unwrap();
    assert_eq!(stock.status.code(), Some(0), "{}", String::from_utf8_lossy(&stock.stderr));
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    assert!(bare.find_reference(&format!("refs/heads/{branch}")).is_err());
    let seed = json_in(&fixture.path, ["push", "origin", &branch]);
    assert_eq!(seed.0, 0, "{}", seed.1);

    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &branch, "--delete"]);
    assert_eq!(exit, stock.status.code().unwrap(), "{reply}");
    assert_success(&reply, "push.delete", "deleteRemoteBranch");
    assert_eq!(reply["result"]["data"]["deletedRemoteOid"], fixture.head.to_string());

    assert!(bare.find_reference(&format!("refs/heads/{branch}")).is_err());
}

#[test]
fn push_delete_matches_git_tracking_ref_removal() {
    let fixture = common::repository();
    let source_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "delete-untracked-remote.git");
    let branch_ref = format!("refs/heads/{STALE_REMOTE_BRANCH}");
    let refspec = format!("{source_branch}:{STALE_REMOTE_BRANCH}");
    add_remote(&fixture.repo, "origin", &bare_path);
    let seed = json_in(&fixture.path, ["push", "origin", &refspec]);
    assert_eq!(seed.0, 0, "{}", seed.1);
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    let tracking_ref = format!("refs/remotes/origin/{STALE_REMOTE_BRANCH}");
    assert_eq!(fixture.repo.refname_to_id(&tracking_ref).unwrap(), fixture.head);

    let stock = ProcessCommand::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["push", "--delete", "origin", STALE_REMOTE_BRANCH])
        .output()
        .unwrap();
    assert_eq!(stock.status.code(), Some(0), "{}", String::from_utf8_lossy(&stock.stderr));
    assert!(fixture.repo.find_reference(&tracking_ref).is_err());
    let seed = json_in(&fixture.path, ["push", "origin", &refspec]);
    assert_eq!(seed.0, 0, "{}", seed.1);
    assert_eq!(fixture.repo.refname_to_id(&tracking_ref).unwrap(), fixture.head);

    let (exit, reply) = json_in(&fixture.path, ["push", "origin", STALE_REMOTE_BRANCH, "--delete"]);
    assert_eq!(exit, stock.status.code().unwrap(), "{reply}");
    assert_success(&reply, "push.delete", "deleteRemoteBranch");
    assert!(bare.find_reference(&branch_ref).is_err());
    assert!(fixture.repo.find_reference(&tracking_ref).is_err());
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
fn fetch_from_a_missing_filesystem_remote_is_refused_as_invalid_input() {
    let fixture = common::repository();
    let missing = fixture.temp.path().join("does-not-exist.git");
    add_remote(&fixture.repo, "origin", &missing);

    let (exit, reply) = json_in(&fixture.path, ["fetch", "origin"]);
    assert_eq!(exit, 2, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn transport_token_flags_parse_and_conflict() {
    let token_commands: BTreeSet<String> = Cli::command()
        .get_subcommands()
        .filter(|command| command.get_arguments().any(|argument| argument.get_id() == "token_env"))
        .map(|command| command.get_name().to_owned())
        .collect();
    assert_eq!(token_commands, BTreeSet::from(["fetch", "pull", "push"].map(str::to_owned)));
    let parsed = Cli::try_parse_from(["gv", "fetch", "origin", "--token-env", "GV_TOKEN"]).unwrap();
    assert!(
        matches!(parsed.command, Command::Fetch { token, .. } if token.token_env.as_deref() == Some("GV_TOKEN"))
    );
    assert!(Cli::try_parse_from(["gv", "push", "origin", "main", "--token-env"]).is_err());
    let parsed =
        Cli::try_parse_from(["gv", "pull", "--policy", "rebase", "--token-file", "/tmp/token"])
            .unwrap();
    assert!(matches!(parsed.command, Command::Pull { token, .. } if token.token_file.is_some()));
    let parsed =
        Cli::try_parse_from(["gv", "push", "origin", "main", "--token-env", "GV_TOKEN"]).unwrap();
    assert!(matches!(parsed.command, Command::Push { token, .. } if token.token_env.is_some()));
    assert!(
        Cli::try_parse_from([
            "gv",
            "fetch",
            "origin",
            "--token-env",
            "GV_TOKEN",
            "--token-file",
            "/tmp/token"
        ])
        .is_err()
    );
}

#[test]
fn submodule_update_token_flags_parse_and_conflict() {
    let env =
        Cli::try_parse_from(["gv", "submodule", "update", "vendor/lib", "--token-env", "GV_TOKEN"])
            .unwrap();
    assert!(matches!(
        env.command,
        Command::Submodule {
            command: gitvane_cli::commands::submodule::SubmoduleCommand::Update { token, .. }
        } if token.token_env.as_deref() == Some("GV_TOKEN")
    ));
    let file = Cli::try_parse_from([
        "gv",
        "submodule",
        "update",
        "vendor/lib",
        "--token-file",
        "/tmp/token",
    ])
    .unwrap();
    assert!(matches!(
        file.command,
        Command::Submodule {
            command: gitvane_cli::commands::submodule::SubmoduleCommand::Update { token, .. }
        } if token.token_file.is_some()
    ));
    assert!(
        Cli::try_parse_from([
            "gv",
            "submodule",
            "update",
            "vendor/lib",
            "--token-env",
            "GV_TOKEN",
            "--token-file",
            "/tmp/token",
        ])
        .is_err()
    );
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
fn daemon_host_credential_refusal_maps_to_typed_cli_json_and_exit() {
    let response = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("credential-session".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("credential-incarnation".to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from("credential-grant".to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::HostCredentialUnavailable,
            message: ProtocolText::try_from("Remote host credentials are unavailable".to_owned())
                .unwrap(),
            data: None,
            git_exit: None,
            typed: None,
        },
    };
    let failure = Failure::from_rpc(response);
    assert_eq!(failure.exit_code(), EXIT_CREDENTIAL);
    let reply: serde_json::Value =
        serde_json::from_str(&Reply::failure(&failure).to_json().unwrap()).unwrap();
    assert_failure(&reply, "remote_host_credential_unavailable", "credential");
    assert_eq!(reply["message"], "Remote host credentials are unavailable");
}

#[test]
fn push_refspec_publishes_source_to_distinct_destination() {
    let fixture = common::repository();
    let source_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "refspec-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    std::fs::write(fixture.path.join("second.txt"), "second\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("second.txt")).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent]).unwrap();
    drop(tree);
    drop(parent);
    let refspec = format!("{}:release", fixture.head);
    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &refspec]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");
    assert_eq!(reply["result"]["data"]["branchName"], "release");
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    assert_eq!(bare.find_reference("refs/heads/release").unwrap().target(), Some(fixture.head));
    assert!(bare.find_reference(&format!("refs/heads/{source_branch}")).is_err());
}

#[test]
fn push_refspec_preserves_a_fully_qualified_destination() {
    let fixture = common::repository();
    let bare_path = init_bare_remote(fixture.temp.path(), "qualified-refspec-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let refspec = format!("{}:refs/heads/release", fixture.head);
    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &refspec]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    assert_eq!(bare.find_reference("refs/heads/release").unwrap().target(), Some(fixture.head));
    assert!(bare.find_reference("refs/heads/refs/heads/release").is_err());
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
    assert_failure(&reply, "push_rejected", "conflict");
    assert_eq!(bare.find_reference("refs/heads/release").unwrap().target(), Some(advanced));
    let (exit, reply) = json_in(&fixture.path, ["push", "origin", &refspec]);
    assert_eq!(exit, 5, "{reply}");
    assert_failure(&reply, "push_non_fast_forward", "conflict");
    assert_eq!(bare.find_reference("refs/heads/release").unwrap().target(), Some(advanced));
}

#[test]
fn push_refspec_accepts_matching_expected_oid() {
    let fixture = common::repository();
    let source = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = init_bare_remote(fixture.temp.path(), "matching-remote.git");
    add_remote(&fixture.repo, "origin", &bare_path);
    let refspec = format!("{source}:release");
    let seeded = json_in(&fixture.path, ["push", "origin", &refspec]);
    assert_eq!(seeded.0, 0, "{}", seeded.1);
    std::fs::write(fixture.path.join("second.txt"), "second\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("second.txt")).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let next = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent])
        .unwrap();
    let (exit, reply) = json_in(
        &fixture.path,
        ["push", "origin", &refspec, "--expected-remote-oid", &fixture.head.to_string()],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "push", "pushRefspec");
    let bare = git2::Repository::open_bare(&bare_path).unwrap();
    assert_eq!(bare.find_reference("refs/heads/release").unwrap().target(), Some(next));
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
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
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
