use crate::common;

use common::{assert_failure, assert_success, gv_in, json_in};
use gitvane_cli::Failure;
use shared_errors::Error;
use std::process::Command;

#[test]
fn cleanup_failure_is_retained_with_primary_failure() {
    let primary = Failure::from(Error::Validation { reason: "command failed".to_owned() });
    let cleanup = Error::Repo {
        operation: "remote_shutdown",
        path: None,
        detail: "connection reset".to_owned(),
    };

    let failure = Failure::settle::<()>(Err(primary), Err(cleanup))
        .expect_err("both command and cleanup failures should be retained");
    let message = failure.message();

    assert!(message.contains("command failed"));
    assert!(message.contains("connection reset"));
}

#[test]
fn cleanup_failure_preserves_git_process_output() {
    let primary = Failure::from(Error::GitExit {
        operation: "remote_git",
        exit_code: 1,
        stdout: "partial output".to_owned(),
        stderr: "command failed".to_owned(),
    });
    let cleanup = Error::Repo {
        operation: "remote_shutdown",
        path: None,
        detail: "connection reset".to_owned(),
    };

    let failure = Failure::settle::<()>(Err(primary), Err(cleanup)).expect_err("both failures");

    assert_eq!(failure.git_output(), Some(("partial output", "command failed")));
}

#[test]
fn no_remotes_reports_an_empty_list() {
    let fixture = common::repository();
    let expected_population = fixture.repo.remotes().unwrap().len();
    assert_eq!(expected_population, 0);
    let (exit, reply) = json_in(&fixture.path, ["remote", "list"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "remote.list", "remotes");
    let remotes = reply["result"]["data"].as_array().unwrap();
    assert_eq!(remotes.len(), expected_population);
    let human = gv_in(&fixture.path, ["remote", "list"]);
    assert!(human.status.success());
    assert_eq!(String::from_utf8(human.stdout).unwrap(), "Remotes\nNo remotes.\n");
}

#[test]
fn configured_remotes_are_listed_sorted_by_name() {
    let fixture = common::repository();
    fixture.repo.remote("origin", "https://example.invalid/origin.git").unwrap();
    fixture.repo.remote("upstream", "https://example.invalid/upstream.git").unwrap();
    let expected_population = fixture.repo.remotes().unwrap().len();
    assert_eq!(expected_population, 2);

    let (exit, reply) = json_in(&fixture.path, ["remote", "list"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "remote.list", "remotes");
    let remotes = reply["result"]["data"].as_array().unwrap();
    assert_eq!(remotes.len(), expected_population);
    assert_eq!(remotes[0]["name"], "origin");
    assert_eq!(remotes[1]["name"], "upstream");

    let human = gv_in(&fixture.path, ["remote", "list"]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    let origin_at = text.find("origin").unwrap();
    let upstream_at = text.find("upstream").unwrap();
    assert!(origin_at < upstream_at, "{text}");
}

#[test]
fn an_unknown_remote_subcommand_is_rejected_as_invalid_input() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["remote", "unknown"]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "validation", "invalid_input");
}

fn git_in(repository: &std::path::Path, arguments: &[&str]) -> std::process::Output {
    Command::new("git").arg("-C").arg(repository).args(arguments).output().unwrap()
}

fn config_and_tracking(repository: &std::path::Path) -> (Vec<u8>, Vec<u8>) {
    let config = git_in(repository, &["config", "--local", "--list"]);
    let tracking = git_in(repository, &["for-each-ref", "--format=%(refname)", "refs/remotes"]);
    assert!(config.status.success());
    assert!(tracking.status.success());
    (config.stdout, tracking.stdout)
}

#[test]
fn remote_add_matches_git_config_and_output() {
    let actual = common::repository();
    let stock = common::repository();
    let arguments = ["remote", "add", "origin", "https://example.invalid/project.git"];
    let expected = git_in(&stock.path, &arguments);
    let observed = gv_in(&actual.path, arguments);
    assert!(expected.status.success());
    assert_eq!(observed.status.code(), expected.status.code());
    assert_eq!(observed.stdout, expected.stdout);
    assert_eq!(observed.stderr, expected.stderr);
    assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
}

#[test]
fn remote_remove_matches_git_config_tracking_and_output() {
    let actual = common::repository();
    let stock = common::repository();
    for fixture in [&actual, &stock] {
        fixture.repo.remote("origin", "https://example.invalid/project.git").unwrap();
        fixture.repo.reference("refs/remotes/origin/main", fixture.head, false, "fixture").unwrap();
    }
    let arguments = ["remote", "remove", "origin"];
    let expected = git_in(&stock.path, &arguments);
    let observed = gv_in(&actual.path, arguments);
    assert!(expected.status.success());
    assert_eq!(observed.status.code(), expected.status.code());
    assert_eq!(observed.stdout, expected.stdout);
    assert_eq!(observed.stderr, expected.stderr);
    assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
}

#[test]
fn remote_rename_matches_git_config_tracking_and_output() {
    let actual = common::repository();
    let stock = common::repository();
    for fixture in [&actual, &stock] {
        fixture.repo.remote("origin", "https://example.invalid/project.git").unwrap();
        fixture.repo.reference("refs/remotes/origin/main", fixture.head, false, "fixture").unwrap();
        let mut config = fixture.repo.config().unwrap();
        config.set_str("branch.main.remote", "origin").unwrap();
        config.set_str("branch.main.merge", "refs/heads/main").unwrap();
        config.set_str("remote.origin.pushurl", "https://example.invalid/push.git").unwrap();
    }
    let arguments = ["remote", "rename", "origin", "upstream"];
    let expected = git_in(&stock.path, &arguments);
    let observed = gv_in(&actual.path, arguments);
    assert!(expected.status.success());
    assert_eq!(observed.status.code(), expected.status.code());
    assert_eq!(observed.stdout, expected.stdout);
    assert_eq!(observed.stderr, expected.stderr);
    assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
}

#[test]
fn leading_dash_remote_names_match_git_for_add_rename_and_remove() {
    const FIRST_NAME: &str = "-origin";
    const SECOND_NAME: &str = "-upstream";
    const URL: &str = "https://example.invalid/project.git";

    let actual = common::repository();
    let stock = common::repository();
    for arguments in [
        &["remote", "add", "--", FIRST_NAME, URL][..],
        &["remote", "rename", "--", FIRST_NAME, SECOND_NAME][..],
        &["remote", "remove", "--", SECOND_NAME][..],
    ] {
        let expected = git_in(&stock.path, arguments);
        let observed = gv_in(&actual.path, arguments);
        assert!(expected.status.success(), "{}", String::from_utf8_lossy(&expected.stderr));
        assert_eq!(observed.status.code(), expected.status.code());
        assert_eq!(observed.stdout, expected.stdout);
        assert_eq!(observed.stderr, expected.stderr);
        assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
    }
}

#[test]
fn leading_dash_remote_url_matches_git_add() {
    const NAME: &str = "origin";
    const URL: &str = "-relative.git";

    let actual = common::repository();
    let stock = common::repository();
    let arguments = ["remote", "add", "--", NAME, URL];
    let expected = git_in(&stock.path, &arguments);
    let observed = gv_in(&actual.path, arguments);
    assert!(expected.status.success(), "{}", String::from_utf8_lossy(&expected.stderr));
    assert_eq!(observed.status.code(), expected.status.code());
    assert_eq!(observed.stdout, expected.stdout);
    assert_eq!(observed.stderr, expected.stderr);
    assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
}

#[test]
fn remote_add_existing_name_matches_git_failure_and_preserves_config() {
    let actual = common::repository();
    let stock = common::repository();
    for fixture in [&actual, &stock] {
        fixture.repo.remote("origin", "https://example.invalid/first.git").unwrap();
    }
    let arguments = ["remote", "add", "origin", "https://example.invalid/second.git"];
    let expected = git_in(&stock.path, &arguments);
    let observed = gv_in(&actual.path, arguments);
    assert!(!expected.status.success());
    assert_eq!(observed.status.code(), expected.status.code());
    assert_eq!(observed.stdout, expected.stdout);
    assert_eq!(observed.stderr, expected.stderr);
    assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
}

#[cfg(unix)]
#[test]
fn remote_rename_reference_transaction_hook_run_matches_git() {
    use std::os::unix::fs::PermissionsExt;

    const EVENT_HOOK: &str =
        "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$(git rev-parse --absolute-git-dir)/hook-events\"\n";

    let actual = common::repository();
    let stock = common::repository();
    let shared_hooks = tempfile::tempdir().unwrap();
    let hooks = shared_hooks.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("reference-transaction");
    std::fs::write(&hook, EVENT_HOOK).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    for fixture in [&actual, &stock] {
        fixture.repo.remote("origin", "https://example.invalid/project.git").unwrap();
        fixture.repo.reference("refs/remotes/origin/main", fixture.head, false, "fixture").unwrap();
        fixture.repo.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    }
    let arguments = ["remote", "rename", "origin", "upstream"];
    let expected = git_in(&stock.path, &arguments);
    let observed = gv_in(&actual.path, arguments);
    assert!(expected.status.success());
    assert_eq!(observed.status.code(), expected.status.code());
    assert_eq!(observed.stdout, expected.stdout);
    assert_eq!(observed.stderr, expected.stderr);
    assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
    let actual_events = actual.repo.path().join("hook-events");
    let stock_events = stock.repo.path().join("hook-events");
    assert_eq!(actual_events.exists(), stock_events.exists());
    if stock_events.exists() {
        let actual_trace = std::fs::read(actual_events).unwrap();
        let stock_trace = std::fs::read(stock_events).unwrap();
        assert!(!stock_trace.is_empty());
        assert_eq!(actual_trace, stock_trace);
    } else {
        assert!(!actual_events.exists());
        assert!(!stock_events.exists());
    }
}

#[cfg(unix)]
#[test]
fn tag_delete_runs_configured_reference_transaction_hook_with_non_utf8_stderr() {
    use std::os::unix::fs::PermissionsExt;

    const HOOK_OUTPUT: &[u8] = b"#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$(git rev-parse --absolute-git-dir)/hook-events\"\nprintf '\\377' >&2\n";
    const TAG_NAME: &str = "v1";

    let actual = common::repository();
    let stock = common::repository();
    for fixture in [&actual, &stock] {
        let hooks = fixture.temp.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let hook = hooks.join("reference-transaction");
        std::fs::write(&hook, HOOK_OUTPUT).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        fixture.repo.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    }

    for fixture in [&actual, &stock] {
        let commit = fixture.repo.find_object(fixture.head, None).unwrap();
        fixture.repo.tag_lightweight(TAG_NAME, &commit, false).unwrap();
    }
    let expected_delete = git_in(&stock.path, &["tag", "-d", TAG_NAME]);
    let observed_delete = gv_in(&actual.path, ["tag", "delete", TAG_NAME]);
    assert!(expected_delete.status.success());
    assert_eq!(observed_delete.status.code(), expected_delete.status.code());
    assert!(std::str::from_utf8(&expected_delete.stderr).is_err());
    let stock_trace = std::fs::read(stock.repo.path().join("hook-events")).unwrap();
    let actual_trace = std::fs::read(actual.repo.path().join("hook-events")).unwrap();
    assert!(!stock_trace.is_empty());
    assert_eq!(actual_trace, stock_trace);
}

#[test]
fn remote_show_matches_git_for_tracking_and_push_configuration() {
    let fixture = common::repository();
    let remote_path = fixture.temp.path().join("remote.git");
    let push_path = fixture.temp.path().join("push.git");
    git2::Repository::init_bare(&remote_path).unwrap();
    git2::Repository::init_bare(&push_path).unwrap();
    fixture.repo.reference("refs/heads/main", fixture.head, false, "fixture").unwrap();
    fixture.repo.set_head("refs/heads/main").unwrap();
    fixture.repo.remote("origin", remote_path.to_str().unwrap()).unwrap();
    fixture.repo.reference("refs/remotes/origin/main", fixture.head, false, "fixture").unwrap();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("remote.origin.pushurl", push_path.to_str().unwrap()).unwrap();
    assert_ne!(remote_path, push_path);
    config.set_str("branch.main.remote", "origin").unwrap();
    config.set_str("branch.main.merge", "refs/heads/main").unwrap();
    assert_eq!(fixture.repo.remotes().unwrap().len(), 1);

    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["remote", "show", "origin"])
        .output()
        .unwrap();
    assert!(stock.status.success());
    assert!(!stock.stdout.is_empty());
    let stock_text = String::from_utf8(stock.stdout.clone()).unwrap();
    assert!(stock_text.contains(remote_path.to_str().unwrap()));
    assert!(stock_text.contains(push_path.to_str().unwrap()));
    let actual = gv_in(&fixture.path, ["remote", "show", "origin"]);
    assert_eq!(actual.status.code(), stock.status.code());
    assert_eq!(actual.stdout, stock.stdout);
    assert_eq!(actual.stderr, stock.stderr);
}

#[test]
fn remote_show_strips_push_url_credentials_from_human_and_json_output() {
    let fixture = common::repository();
    let remote_path = fixture.temp.path().join("remote.git");
    git2::Repository::init_bare(&remote_path).unwrap();
    fixture.repo.remote("origin", remote_path.to_str().unwrap()).unwrap();
    let mut config = fixture.repo.config().unwrap();
    config
        .set_str(
            "remote.origin.pushurl",
            "https://secret-user:secret-token@example.invalid/push.git",
        )
        .unwrap();

    let human = gv_in(&fixture.path, ["remote", "show", "origin"]);
    assert!(human.status.success());
    let human_text = String::from_utf8(human.stdout).unwrap();
    assert!(human_text.contains("https://example.invalid/push.git"));
    assert!(!human_text.contains("secret-user"));
    assert!(!human_text.contains("secret-token"));

    let (exit, reply) = json_in(&fixture.path, ["remote", "show", "origin"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "remote.show", "remoteShow");
    let serialized = reply.to_string();
    assert!(serialized.contains("https://example.invalid/push.git"));
    assert!(!serialized.contains("secret-user"));
    assert!(!serialized.contains("secret-token"));
}

#[test]
fn remote_show_missing_remote_matches_git_exit_and_error() {
    let fixture = common::repository();
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["remote", "show", "missing"])
        .output()
        .unwrap();
    assert!(!stock.status.success());
    assert!(!stock.stderr.is_empty());
    let actual = gv_in(&fixture.path, ["remote", "show", "missing"]);
    assert_eq!(actual.status.code(), stock.status.code());
    assert_eq!(actual.stdout, stock.stdout);
    assert_eq!(actual.stderr, stock.stderr);
}

#[test]
fn remote_add_stores_literal_url_despite_instead_of() {
    let actual = common::repository();
    let stock = common::repository();
    for fixture in [&actual, &stock] {
        fixture
            .repo
            .config()
            .unwrap()
            .set_str("url.https://example.invalid/.insteadOf", "alias:")
            .unwrap();
    }
    let arguments = ["remote", "add", "origin", "alias:project.git"];
    let expected = git_in(&stock.path, &arguments);
    let observed = gv_in(&actual.path, arguments);
    assert!(expected.status.success());
    assert_eq!(observed.status.code(), expected.status.code());
    assert_eq!(observed.stdout, expected.stdout);
    assert_eq!(observed.stderr, expected.stderr);
    assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
    assert_eq!(
        actual.repo.config().unwrap().get_string("remote.origin.url").unwrap(),
        "alias:project.git"
    );
}

#[test]
fn remote_show_matches_git_for_branch_states_and_ambiguous_head() {
    let fixture = common::repository();
    let remote_path = fixture.temp.path().join("remote.git");
    let remote = git2::Repository::init_bare(&remote_path).unwrap();
    fixture.repo.remote("origin", remote_path.to_str().unwrap()).unwrap();
    fixture
        .repo
        .find_remote("origin")
        .unwrap()
        .push(
            &[
                "HEAD:refs/heads/main",
                "HEAD:refs/heads/alias",
                "HEAD:refs/heads/ahead",
                "HEAD:refs/heads/é",
            ],
            None,
        )
        .unwrap();
    remote.set_head("refs/heads/main").unwrap();
    let tree = fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let newer =
        fixture.repo.commit(None, &signature, &signature, "newer", &tree, &[&parent]).unwrap();
    for (name, oid) in
        [("main", fixture.head), ("ahead", newer), ("behind", fixture.head), ("é", fixture.head)]
    {
        fixture.repo.reference(&format!("refs/heads/{name}"), oid, true, "fixture").unwrap();
    }
    fixture
        .repo
        .find_remote("origin")
        .unwrap()
        .push(&["refs/heads/ahead:refs/heads/behind"], None)
        .unwrap();
    fixture.repo.reference("refs/remotes/origin/stale", fixture.head, false, "fixture").unwrap();
    fixture.repo.reference("refs/remotes/origin/main", fixture.head, false, "fixture").unwrap();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("branch.main.remote", "origin").unwrap();
    config.set_str("branch.main.merge", "refs/heads/main").unwrap();
    config.set_str("remote.origin.push", "refs/heads/*:refs/heads/*").unwrap();
    for ambiguous in [false, true] {
        if ambiguous {
            std::fs::write(remote.path().join("HEAD"), format!("{}\n", fixture.head)).unwrap();
        }
        assert!(remote.references().unwrap().count() >= 3);
        let expected = git_in(&fixture.path, &["remote", "show", "origin"]);
        let observed = gv_in(&fixture.path, ["remote", "show", "origin"]);
        assert!(expected.status.success());
        assert_eq!(observed.status.code(), expected.status.code());
        assert_eq!(observed.stdout, expected.stdout);
        assert_eq!(observed.stderr, expected.stderr);
    }
}

#[cfg(unix)]
#[test]
fn remote_show_preserves_configured_ssh_command_and_caller_environment() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = common::repository();
    let remote_path = fixture.temp.path().join("remote.git");
    git2::Repository::init_bare(&remote_path).unwrap();
    fixture.repo.remote("origin", remote_path.to_str().unwrap()).unwrap();
    fixture.repo.find_remote("origin").unwrap().push(&["HEAD:refs/heads/main"], None).unwrap();
    let helper = fixture.temp.path().join("ssh-helper");
    let trace = fixture.temp.path().join("ssh-trace");
    std::fs::write(&helper, "#!/bin/sh\ntest \"$GITVANE_REMOTE_SHOW_CALLER\" = inherited || exit 91\nprintf '%s\\n' \"$@\" >> \"$GITVANE_REMOTE_SHOW_TRACE\"\nfor argument do command=$argument; done\nexec sh -c \"$command\"\n").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    fixture.repo.config().unwrap().set_str("core.sshCommand", helper.to_str().unwrap()).unwrap();
    fixture
        .repo
        .remote_set_url("origin", &format!("ssh://example.test{}", remote_path.display()))
        .unwrap();
    for caller_config in [false, true] {
        if caller_config {
            fixture.repo.config().unwrap().set_str("core.sshCommand", "false").unwrap();
        }
        let expected = Command::new("git")
            .arg("-C")
            .arg(&fixture.path)
            .args(["remote", "show", "origin"])
            .env("GITVANE_REMOTE_SHOW_CALLER", "inherited")
            .env("GITVANE_REMOTE_SHOW_TRACE", &trace)
            .env("GIT_CONFIG_COUNT", if caller_config { "1" } else { "0" })
            .env("GIT_CONFIG_KEY_0", "core.sshCommand")
            .env("GIT_CONFIG_VALUE_0", &helper)
            .env("GIT_SSH_VARIANT", "ssh")
            .env_remove("GIT_SSH_COMMAND")
            .env_remove("GIT_SSH")
            .output()
            .unwrap();
        let previous = std::fs::metadata(&trace).unwrap().len();
        assert!(previous > 0);
        let observed = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&fixture.path)
            .args(["remote", "show", "origin"])
            .env("GITVANE_REMOTE_SHOW_CALLER", "inherited")
            .env("GITVANE_REMOTE_SHOW_TRACE", &trace)
            .env("GIT_CONFIG_COUNT", if caller_config { "1" } else { "0" })
            .env("GIT_CONFIG_KEY_0", "core.sshCommand")
            .env("GIT_CONFIG_VALUE_0", &helper)
            .env("GIT_SSH_VARIANT", "ssh")
            .env_remove("GIT_SSH_COMMAND")
            .env_remove("GIT_SSH")
            .output()
            .unwrap();
        assert!(expected.status.success(), "{expected:?}");
        assert_eq!(observed.status.code(), expected.status.code(), "{observed:?}");
        assert_eq!(observed.stdout, expected.stdout);
        assert_eq!(observed.stderr, expected.stderr);
        assert!(std::fs::metadata(&trace).unwrap().len() > previous);
    }
}

#[test]
fn remote_show_rebase_and_mirror_match_git() {
    let fixture = common::repository();
    let remote_path = fixture.temp.path().join("remote.git");
    let remote = git2::Repository::init_bare(&remote_path).unwrap();
    fixture.repo.remote("origin", remote_path.to_str().unwrap()).unwrap();
    fixture.repo.find_remote("origin").unwrap().push(&["HEAD:refs/heads/main"], None).unwrap();
    remote.set_head("refs/heads/main").unwrap();
    fixture.repo.reference("refs/heads/main", fixture.head, true, "fixture").unwrap();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("branch.main.remote", "origin").unwrap();
    config.set_str("branch.main.merge", "refs/heads/main").unwrap();
    let mut cases = 0;
    for rebase in ["true", "false", "interactive", "i", "merges", "m", "preserve", "p", "invalid"] {
        config.set_str("branch.main.rebase", rebase).unwrap();
        for mirror in [false, true] {
            config.set_bool("remote.origin.mirror", mirror).unwrap();
            let expected = git_in(&fixture.path, &["remote", "show", "origin"]);
            let observed = gv_in(&fixture.path, ["remote", "show", "origin"]);
            assert!(expected.status.success(), "{expected:?}");
            assert!(!expected.stdout.is_empty());
            assert_eq!(observed.status.code(), expected.status.code());
            assert_eq!(observed.stdout, expected.stdout, "rebase={rebase}, mirror={mirror}");
            assert_eq!(observed.stderr, expected.stderr);
            cases += 1;
        }
    }
    assert_eq!(cases, 18);
}

#[test]
fn remote_show_warns_for_all_branches_before_connecting() {
    let fixture = common::repository();
    let remote_path = fixture.temp.path().join("remote.git");
    git2::Repository::init_bare(&remote_path).unwrap();
    fixture.repo.remote("origin", remote_path.to_str().unwrap()).unwrap();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("branch.unattached.rebase", "bogus").unwrap();
    config.set_str("branch.other.remote", "upstream").unwrap();
    config.set_str("branch.other.merge", "refs/heads/main").unwrap();
    config.set_str("branch.other.rebase", "invalid").unwrap();
    config.set_str("branch.no-merge.remote", "origin").unwrap();
    config.set_str("branch.no-merge.rebase", "bogus").unwrap();
    let mut rebase_entries = 0;
    config
        .entries(Some("^branch\\..*\\.rebase$"))
        .unwrap()
        .for_each(|_| rebase_entries += 1)
        .unwrap();
    assert_eq!(rebase_entries, 3);
    let warnings = "warning: unhandled branch.unattached.rebase=bogus; assuming 'true'\nwarning: unhandled branch.other.rebase=invalid; assuming 'true'\nwarning: unhandled branch.no-merge.rebase=bogus; assuming 'true'\n";
    let mut cases = 0;
    for (target, connected) in [
        (remote_path, true),
        (fixture.temp.path().to_path_buf(), false),
        (fixture.temp.path().join("missing.git"), false),
    ] {
        fixture.repo.remote_set_url("origin", target.to_str().unwrap()).unwrap();
        let expected = git_in(&fixture.path, &["remote", "show", "origin"]);
        let observed = gv_in(&fixture.path, ["remote", "show", "origin"]);
        assert_eq!(expected.status.success(), connected, "{expected:?}");
        assert_eq!(observed.status.success(), connected, "{observed:?}");
        let expected_stderr = String::from_utf8(expected.stderr).unwrap();
        let observed_stderr = String::from_utf8(observed.stderr).unwrap();
        assert!(expected_stderr.starts_with(warnings), "{expected_stderr}");
        assert!(observed_stderr.starts_with(warnings), "{observed_stderr}");
        assert_eq!(observed.stdout, expected.stdout);
        if connected {
            assert_eq!(observed_stderr, expected_stderr);
        } else {
            assert!(expected_stderr.len() > warnings.len());
            assert!(observed_stderr.len() > warnings.len());
        }
        cases += 1;
    }
    assert_eq!(cases, 3);
}

#[test]
fn remote_show_prints_each_pushurl_like_git() {
    let fixture = common::repository();
    let remote_path = fixture.temp.path().join("remote.git");
    git2::Repository::init_bare(&remote_path).unwrap();
    fixture.repo.remote("origin", remote_path.to_str().unwrap()).unwrap();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("url.https://example.test/.insteadOf", "alias:").unwrap();
    config.set_str("url.https://example.test/first.git.insteadOf", "alias:first").unwrap();
    config.set_str("url.https://push.example.test/.pushInsteadOf", "alias:").unwrap();
    config
        .set_multivar(
            "url.https://push.example.test/.pushInsteadOf",
            "^$",
            remote_path.to_str().unwrap(),
        )
        .unwrap();
    for explicit in [true, false] {
        if explicit {
            config.set_multivar("remote.origin.pushurl", "^$", "alias:first").unwrap();
            config.set_multivar("remote.origin.pushurl", "^$", "alias:second.git").unwrap();
        } else {
            config.remove_multivar("remote.origin.pushurl", ".*").unwrap();
        }
        let expected = git_in(&fixture.path, &["remote", "show", "origin"]);
        let observed = gv_in(&fixture.path, ["remote", "show", "origin"]);
        assert!(expected.status.success(), "{expected:?}");
        let output = String::from_utf8_lossy(&expected.stdout);
        assert_eq!(output.matches("Push  URL:").count(), if explicit { 2 } else { 1 });
        assert!(output.contains(if explicit {
            "https://example.test/first.git"
        } else {
            "https://push.example.test/"
        }));
        assert_eq!(observed.status.code(), expected.status.code());
        assert_eq!(observed.stdout, expected.stdout);
        assert_eq!(observed.stderr, expected.stderr);
    }
}

#[test]
fn remote_add_local_and_worktree_names_match_git() {
    for worktree in [false, true] {
        let actual = common::repository();
        let stock = common::repository();
        for fixture in [&actual, &stock] {
            fixture.repo.config().unwrap().set_bool("extensions.worktreeConfig", true).unwrap();
            let scope = if worktree { "--worktree" } else { "--local" };
            assert!(
                git_in(
                    &fixture.path,
                    &[
                        "config",
                        scope,
                        "remote.origin.fetch",
                        "+refs/heads/*:refs/remotes/origin/*"
                    ]
                )
                .status
                .success()
            );
        }
        let worktree_config = std::fs::read(actual.repo.path().join("config.worktree")).ok();
        assert_eq!(worktree_config.is_some(), worktree);
        let arguments = ["remote", "add", "origin", "https://example.test/new.git"];
        let expected = git_in(&stock.path, &arguments);
        let observed = gv_in(&actual.path, arguments);
        assert_eq!(expected.status.code(), Some(3));
        assert_eq!(observed.status.code(), expected.status.code());
        assert_eq!(observed.stderr, expected.stderr);
        assert_eq!(config_and_tracking(&actual.path), config_and_tracking(&stock.path));
        assert_eq!(std::fs::read(actual.repo.path().join("config.worktree")).ok(), worktree_config);
    }
}

#[test]
fn remote_add_ignores_global_name_like_git() {
    let fixture = common::repository();
    let global = fixture.temp.path().join(".gitconfig");
    std::fs::write(&global, "[remote \"origin\"]\nurl = https://example.test/global.git\n")
        .unwrap();
    for program in ["git", env!("CARGO_BIN_EXE_gv")] {
        let visible = Command::new(program)
            .current_dir(&fixture.path)
            .args(if program == "git" {
                &["config", "--get", "remote.origin.url"][..]
            } else {
                &["remote", "list"][..]
            })
            .env("HOME", fixture.temp.path())
            .env("XDG_CONFIG_HOME", fixture.temp.path())
            .env_remove("GIT_CONFIG_GLOBAL")
            .output()
            .unwrap();
        assert!(visible.status.success(), "{program}: {visible:?}");
        assert!(
            String::from_utf8_lossy(&visible.stdout).contains("https://example.test/global.git"),
            "{program}: {visible:?}"
        );
        let output = Command::new(program)
            .current_dir(&fixture.path)
            .args(["remote", "add", "origin", "https://example.test/local.git"])
            .env("HOME", fixture.temp.path())
            .env("XDG_CONFIG_HOME", fixture.temp.path())
            .env_remove("GIT_CONFIG_GLOBAL")
            .output()
            .unwrap();
        assert!(output.status.success(), "{program}: {output:?}");
        assert_eq!(
            fixture
                .repo
                .config()
                .unwrap()
                .open_level(git2::ConfigLevel::Local)
                .unwrap()
                .get_string("remote.origin.url")
                .unwrap(),
            "https://example.test/local.git"
        );
        fixture.repo.remote_delete("origin").unwrap();
    }
}

#[test]
fn remote_show_network_failure_keeps_git_exit_status() {
    let fixture = common::repository();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("git://{}/missing.git", listener.local_addr().unwrap());
    drop(listener);
    fixture.repo.remote("origin", &url).unwrap();
    let expected = git_in(&fixture.path, &["remote", "show", "origin"]);
    let observed = gv_in(&fixture.path, ["remote", "show", "origin"]);
    assert_eq!(expected.status.code(), Some(128));
    assert_eq!(observed.status.code(), expected.status.code());
    assert!(!observed.stderr.is_empty());
}

#[test]
fn remote_show_keeps_the_typed_error_for_an_unusable_url() {
    let fixture = common::repository();
    fixture.repo.remote("origin", "http://user@example.test/repo.git").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["remote", "show", "origin"]);
    assert_ne!(exit, 128);
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn remote_reopen_help_describes_reopening_a_recent_repository() {
    use clap::CommandFactory;
    let mut cli = gitvane_cli::Cli::command();
    let command = cli.find_subcommand_mut("remote-host").unwrap();
    let reopen = command.find_subcommand_mut("reopen").unwrap();
    assert_eq!(reopen.get_about().unwrap().to_string(), "Reopen a recent remote repository");
}
