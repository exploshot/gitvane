use crate::common;
use test_support::git_output as git_in;

use common::{assert_failure, assert_success, gv_in, json_in};
use std::process::Command;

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
fn remote_set_url_matches_git_config_and_output() {
    let actual = common::repository();
    let stock = common::repository();
    for fixture in [&actual, &stock] {
        fixture.repo.remote("origin", "https://example.invalid/project.git").unwrap();
    }
    let arguments = ["remote", "set-url", "origin", "https://example.invalid/moved.git"];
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
    fixture.repo.reference("refs/remotes/origin/main", fixture.head, true, "fixture").unwrap();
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
        let expected = test_support::git_command(&fixture.path)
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
        assert_eq!(observed.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_INTERNAL)));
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
        let reopened = git2::Repository::open(&fixture.path).unwrap();
        assert_eq!(
            reopened
                .config()
                .unwrap()
                .open_level(git2::ConfigLevel::Local)
                .unwrap()
                .get_string("remote.origin.url")
                .unwrap(),
            "https://example.test/local.git"
        );
        reopened.remote_delete("origin").unwrap();
    }
}

#[test]
fn remote_show_network_failure_reports_the_git_exit_status_in_json() {
    let fixture = common::repository();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("git://{}/missing.git", listener.local_addr().unwrap());
    drop(listener);
    fixture.repo.remote("origin", &url).unwrap();
    let expected = git_in(&fixture.path, &["remote", "show", "origin"]);
    let observed = gv_in(&fixture.path, ["remote", "show", "origin"]);
    assert_eq!(expected.status.code(), Some(128));
    assert_eq!(observed.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_INTERNAL)));
    assert!(!observed.stderr.is_empty());
    let (exit, reply) = json_in(&fixture.path, ["remote", "show", "origin"]);
    assert_eq!(exit, i32::from(gitvane_cli::reply::EXIT_INTERNAL));
    assert_eq!(reply["gitExitCode"], 128);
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
