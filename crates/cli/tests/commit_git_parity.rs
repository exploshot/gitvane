use crate::common;

use common::{AUTHOR, EMAIL, gv_in, repository};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

const AMENDED_MESSAGE: &str = "corrected message";
const SECOND_FILE: &str = "second.txt";
const SECOND_CONTENT: &str = "second commit\n";
const SECOND_MESSAGE: &str = "second commit";
const ENV_MESSAGE: &str = "identity override";
const AUTHOR_NAME_ENV: &str = "GIT_AUTHOR_NAME";
const AUTHOR_EMAIL_ENV: &str = "GIT_AUTHOR_EMAIL";
const COMMITTER_NAME_ENV: &str = "GIT_COMMITTER_NAME";
const COMMITTER_EMAIL_ENV: &str = "GIT_COMMITTER_EMAIL";
const AUTHOR_OVERRIDE: &str = "Override Author";
const AUTHOR_OVERRIDE_EMAIL: &str = "author@override.invalid";
const COMMITTER_OVERRIDE: &str = "Override Committer";
const COMMITTER_OVERRIDE_EMAIL: &str = "committer@override.invalid";
const LOCAL_TIMEZONE: &str = "UTC-03";
const LOCAL_OFFSET_MINUTES: i32 = 3 * 60;
#[cfg(unix)]
const HOOK_STDOUT: &str = "pre-commit stdout\n";
#[cfg(unix)]
const HOOK_STDERR: &str = "commit-msg stderr\n";
#[cfg(unix)]
const EXPECTED_HOOK_OUTPUT_COUNT: usize = 1;
#[cfg(unix)]
const AMEND_HOOKS: [&str; 4] = ["pre-commit", "commit-msg", "post-commit", "post-rewrite"];

fn git(repository: &Path, args: &[&str]) -> Output {
    Command::new("git").arg("-C").arg(repository).args(args).output().unwrap()
}

fn configure_identity(repo: &git2::Repository) {
    let mut config = repo.config().unwrap();
    config.set_str("user.name", AUTHOR).unwrap();
    config.set_str("user.email", EMAIL).unwrap();
}

fn add_second_commit(repository: &Path) {
    std::fs::write(repository.join(SECOND_FILE), SECOND_CONTENT).unwrap();
    let staged = git(repository, &["add", SECOND_FILE]);
    assert_eq!(staged.status.code(), Some(0), "{staged:?}");
    let committed = git(repository, &["commit", "-m", SECOND_MESSAGE]);
    assert_eq!(committed.status.code(), Some(0), "{committed:?}");
}

#[test]
fn default_author_offset_matches_git_in_local_timezone() {
    let stock = repository();
    let gv = repository();
    for fixture in [&stock, &gv] {
        configure_identity(&fixture.repo);
        std::fs::write(fixture.path.join(SECOND_FILE), SECOND_CONTENT).unwrap();
        let staged = git(&fixture.path, &["add", SECOND_FILE]);
        assert!(staged.status.success(), "{staged:?}");
    }
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(&stock.path)
        .args(["commit", "-m", SECOND_MESSAGE])
        .env("TZ", LOCAL_TIMEZONE)
        .env_remove("GIT_AUTHOR_DATE")
        .env_remove("GIT_COMMITTER_DATE")
        .output()
        .unwrap();
    let gv_output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&gv.path)
        .args(["commit", "-m", SECOND_MESSAGE])
        .env("TZ", LOCAL_TIMEZONE)
        .env_remove("GIT_AUTHOR_DATE")
        .env_remove("GIT_COMMITTER_DATE")
        .output()
        .unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
    let stock_author = stock.repo.head().unwrap().peel_to_commit().unwrap().author().when();
    let gv_author = gv.repo.head().unwrap().peel_to_commit().unwrap().author().when();
    assert_eq!(stock_author.offset_minutes(), LOCAL_OFFSET_MINUTES);
    assert_eq!(gv_author.offset_minutes(), stock_author.offset_minutes());
}

#[test]
#[cfg(unix)]
fn successful_commit_hook_output_reaches_cli_like_git() {
    let stock = repository();
    let gv = repository();
    for fixture in [&stock, &gv] {
        configure_identity(&fixture.repo);
        std::fs::write(fixture.path.join(SECOND_FILE), SECOND_CONTENT).unwrap();
        assert!(git(&fixture.path, &["add", SECOND_FILE]).status.success());
        let hooks = fixture.temp.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let hook = hooks.join("pre-commit");
        std::fs::write(
            &hook,
            format!(
                "#!/bin/sh\nprintf '%s\\n' '{HOOK_STDOUT}'\nprintf '%s\\n' '{HOOK_STDERR}' >&2\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        fixture.repo.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    }

    let stock_output = git(&stock.path, &["commit", "-m", SECOND_MESSAGE]);
    let gv_output = gv_in(&gv.path, ["commit", "-m", SECOND_MESSAGE]);
    assert!(stock_output.status.success(), "{stock_output:?}");
    assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
    assert!(!String::from_utf8_lossy(&stock_output.stdout).contains(HOOK_STDOUT));
    assert!(String::from_utf8_lossy(&stock_output.stderr).contains(HOOK_STDOUT));
    assert!(String::from_utf8_lossy(&stock_output.stderr).contains(HOOK_STDERR));
    assert!(!String::from_utf8_lossy(&gv_output.stdout).contains(HOOK_STDOUT), "{gv_output:?}");
    for marker in [HOOK_STDOUT, HOOK_STDERR] {
        assert_eq!(
            gv_output
                .stderr
                .windows(marker.len())
                .filter(|part| *part == marker.as_bytes())
                .count(),
            EXPECTED_HOOK_OUTPUT_COUNT,
            "{gv_output:?}"
        );
    }
}

fn assert_message_only_amend_matches_git(root: bool) {
    let stock = repository();
    let gv = repository();
    configure_identity(&stock.repo);
    configure_identity(&gv.repo);
    if !root {
        add_second_commit(&stock.path);
        add_second_commit(&gv.path);
    }

    let stock_before = stock.repo.head().unwrap().peel_to_commit().unwrap();
    let gv_before = gv.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(stock_before.parent_count(), gv_before.parent_count());
    assert_eq!(stock_before.tree_id(), gv_before.tree_id());
    assert_eq!(index_tree(&stock.repo), stock_before.tree_id());
    assert_eq!(index_tree(&gv.repo), gv_before.tree_id());

    let stock_output = git(&stock.path, &["commit", "--amend", "-m", AMENDED_MESSAGE]);
    let gv_output = gv_in(&gv.path, ["commit", "--amend", "-m", AMENDED_MESSAGE]);
    assert_eq!(stock_output.status.code(), Some(0), "{stock_output:?}");
    assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");

    let stock_after = stock.repo.head().unwrap().peel_to_commit().unwrap();
    let gv_after = gv.repo.head().unwrap().peel_to_commit().unwrap();
    assert_ne!(stock_after.id(), stock_before.id());
    assert_ne!(gv_after.id(), gv_before.id());
    assert_eq!(stock_after.message().unwrap().trim_end(), AMENDED_MESSAGE);
    assert_eq!(gv_after.message().unwrap().trim_end(), stock_after.message().unwrap().trim_end());
    assert_eq!(stock_after.tree_id(), stock_before.tree_id());
    assert_eq!(gv_after.tree_id(), stock_after.tree_id());
    assert_eq!(parents(&stock_after), parents(&stock_before));
    assert_eq!(parents(&gv_after), parents(&gv_before));
    assert_eq!(stock_after.parent_count(), gv_after.parent_count());
    assert_eq!(identity(&stock_after.author()), identity(&stock_before.author()));
    assert_eq!(identity(&gv_after.author()), identity(&gv_before.author()));
    assert_eq!(index_tree(&stock.repo), stock_after.tree_id());
    assert_eq!(index_tree(&gv.repo), gv_after.tree_id());

    let stock_status = git(&stock.path, &["status", "--porcelain"]);
    let gv_status = git(&gv.path, &["status", "--porcelain"]);
    assert_eq!(stock_status.status.code(), Some(0));
    assert_eq!(gv_status.status.code(), stock_status.status.code());
    assert_eq!(gv_status.stdout, stock_status.stdout);
    assert!(stock_status.stdout.is_empty());
}

#[test]
fn root_message_only_amend_matches_git() {
    assert_message_only_amend_matches_git(true);
}

#[test]
fn nonroot_message_only_amend_matches_git() {
    assert_message_only_amend_matches_git(false);
}

#[test]
fn author_and_committer_environment_match_git_independently() {
    let scenarios: [&[(&str, &str)]; 3] = [
        &[(AUTHOR_NAME_ENV, AUTHOR_OVERRIDE)],
        &[(COMMITTER_EMAIL_ENV, COMMITTER_OVERRIDE_EMAIL)],
        &[
            (AUTHOR_NAME_ENV, AUTHOR_OVERRIDE),
            (AUTHOR_EMAIL_ENV, AUTHOR_OVERRIDE_EMAIL),
            (COMMITTER_NAME_ENV, COMMITTER_OVERRIDE),
            (COMMITTER_EMAIL_ENV, COMMITTER_OVERRIDE_EMAIL),
        ],
    ];
    for overrides in scenarios {
        let stock = repository();
        let gv = repository();
        configure_identity(&stock.repo);
        configure_identity(&gv.repo);
        for fixture in [&stock, &gv] {
            std::fs::write(fixture.path.join(SECOND_FILE), SECOND_CONTENT).unwrap();
            let staged = git(&fixture.path, &["add", SECOND_FILE]);
            assert!(staged.status.success(), "{staged:?}");
        }
        let mut stock_command = Command::new("git");
        stock_command.arg("-C").arg(&stock.path).args(["commit", "-m", ENV_MESSAGE]);
        let mut gv_command = Command::new(env!("CARGO_BIN_EXE_gv"));
        gv_command.arg("--repo").arg(&gv.path).args(["commit", "-m", ENV_MESSAGE]);
        for command in [&mut stock_command, &mut gv_command] {
            command.env_remove(AUTHOR_NAME_ENV).env_remove(AUTHOR_EMAIL_ENV);
            command.env_remove(COMMITTER_NAME_ENV).env_remove(COMMITTER_EMAIL_ENV);
            command.envs(overrides.iter().copied());
        }
        let stock_output = stock_command.output().unwrap();
        let gv_output = gv_command.output().unwrap();
        assert!(stock_output.status.success(), "{stock_output:?}");
        assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
        let stock_commit = stock.repo.head().unwrap().peel_to_commit().unwrap();
        let gv_commit = gv.repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(gv_commit.author().name_bytes(), stock_commit.author().name_bytes());
        assert_eq!(gv_commit.author().email_bytes(), stock_commit.author().email_bytes());
        assert_eq!(gv_commit.committer().name_bytes(), stock_commit.committer().name_bytes());
        assert_eq!(gv_commit.committer().email_bytes(), stock_commit.committer().email_bytes());
    }
}

#[test]
fn environment_identity_works_without_configured_user_identity() {
    let stock = repository();
    let gv = repository();
    for fixture in [&stock, &gv] {
        std::fs::write(fixture.path.join(SECOND_FILE), SECOND_CONTENT).unwrap();
        let staged = git(&fixture.path, &["add", SECOND_FILE]);
        assert!(staged.status.success(), "{staged:?}");
    }
    let isolated_home = stock.temp.path().join("isolated-home");
    std::fs::create_dir(&isolated_home).unwrap();
    let isolated_config = stock.temp.path().join("isolated.gitconfig");
    std::fs::write(&isolated_config, "").unwrap();
    for fixture in [&stock, &gv] {
        let identity = Command::new("git")
            .arg("-C")
            .arg(&fixture.path)
            .args(["config", "--get", "user.name"])
            .env("GIT_CONFIG_GLOBAL", &isolated_config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &isolated_home)
            .output()
            .unwrap();
        assert!(!identity.status.success(), "{identity:?}");
    }
    let overrides = [
        (AUTHOR_NAME_ENV, AUTHOR_OVERRIDE),
        (AUTHOR_EMAIL_ENV, AUTHOR_OVERRIDE_EMAIL),
        (COMMITTER_NAME_ENV, COMMITTER_OVERRIDE),
        (COMMITTER_EMAIL_ENV, COMMITTER_OVERRIDE_EMAIL),
    ];
    let stock_output = Command::new("git")
        .arg("-C")
        .arg(&stock.path)
        .args(["commit", "-m", ENV_MESSAGE])
        .envs(overrides)
        .env("GIT_CONFIG_GLOBAL", &isolated_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", &isolated_home)
        .output()
        .unwrap();
    let gv_output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&gv.path)
        .args(["commit", "-m", ENV_MESSAGE])
        .envs(overrides)
        .env("GIT_CONFIG_GLOBAL", &isolated_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", &isolated_home)
        .output()
        .unwrap();
    assert!(stock_output.status.success(), "{stock_output:?}");
    assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
    let stock_commit = stock.repo.head().unwrap().peel_to_commit().unwrap();
    let gv_commit = gv.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(gv_commit.author().name_bytes(), stock_commit.author().name_bytes());
    assert_eq!(gv_commit.author().email_bytes(), stock_commit.author().email_bytes());
    assert_eq!(gv_commit.committer().name_bytes(), stock_commit.committer().name_bytes());
    assert_eq!(gv_commit.committer().email_bytes(), stock_commit.committer().email_bytes());
}

#[test]
#[cfg(unix)]
fn rejecting_commit_msg_hook_preserves_head_and_index_for_message_only_amend() {
    let stock = repository();
    let gv = repository();
    configure_identity(&stock.repo);
    configure_identity(&gv.repo);
    for fixture in [&stock, &gv] {
        let hooks = fixture.temp.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let hook = hooks.join("commit-msg");
        std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        fixture.repo.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    }

    let stock_before = stock.repo.head().unwrap().target().unwrap();
    let gv_before = gv.repo.head().unwrap().target().unwrap();
    let stock_index = index_tree(&stock.repo);
    let gv_index = index_tree(&gv.repo);

    let stock_output = git(&stock.path, &["commit", "--amend", "-m", AMENDED_MESSAGE]);
    let gv_output = gv_in(&gv.path, ["commit", "--amend", "-m", AMENDED_MESSAGE]);
    assert_ne!(stock_output.status.code(), Some(0), "{stock_output:?}");
    assert_eq!(gv_output.status.code(), Some(common::REFUSED_EXIT), "{gv_output:?}");
    let (json_exit, json_reply) =
        common::json_in(&gv.path, ["commit", "--amend", "-m", AMENDED_MESSAGE]);
    assert_eq!(json_exit, common::REFUSED_EXIT, "{json_reply}");
    common::assert_failure(&json_reply, "commit_hook_rejected", "refused");
    assert_eq!(stock.repo.head().unwrap().target().unwrap(), stock_before);
    assert_eq!(gv.repo.head().unwrap().target().unwrap(), gv_before);
    assert_eq!(index_tree(&stock.repo), stock_index);
    assert_eq!(index_tree(&gv.repo), gv_index);
}

#[test]
#[cfg(unix)]
fn message_only_amend_runs_git_hooks_in_git_order() {
    let stock = repository();
    let gv = repository();
    configure_identity(&stock.repo);
    configure_identity(&gv.repo);
    for fixture in [&stock, &gv] {
        let hooks = fixture.temp.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        for name in AMEND_HOOKS {
            let hook = hooks.join(name);
            std::fs::write(&hook, format!("#!/bin/sh\nprintf '{name}\\n' >> hook-order\n"))
                .unwrap();
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        fixture.repo.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    }

    let stock_output = git(&stock.path, &["commit", "--amend", "-m", AMENDED_MESSAGE]);
    let gv_output = gv_in(&gv.path, ["commit", "--amend", "-m", AMENDED_MESSAGE]);
    assert_eq!(stock_output.status.code(), Some(0), "{stock_output:?}");
    assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
    let stock_hooks = std::fs::read_to_string(stock.path.join("hook-order")).unwrap();
    let gv_hooks = std::fs::read_to_string(gv.path.join("hook-order")).unwrap();
    assert_eq!(stock_hooks.lines().collect::<Vec<_>>(), AMEND_HOOKS);
    assert_eq!(gv_hooks, stock_hooks);
}

#[test]
#[cfg(unix)]
fn successful_commit_hook_output_reaches_cli_streams_like_git() {
    for amend in [false, true] {
        let stock = repository();
        let gv = repository();
        for fixture in [&stock, &gv] {
            configure_identity(&fixture.repo);
            if !amend {
                std::fs::write(fixture.path.join(SECOND_FILE), SECOND_CONTENT).unwrap();
                let staged = git(&fixture.path, &["add", SECOND_FILE]);
                assert!(staged.status.success(), "{staged:?}");
            }
            let hooks = fixture.temp.path().join("hooks");
            std::fs::create_dir(&hooks).unwrap();
            for (name, script) in [
                ("pre-commit", "#!/bin/sh\nprintf 'pre-commit stdout\\n'\n"),
                ("commit-msg", "#!/bin/sh\nprintf 'commit-msg stderr\\n' >&2\n"),
            ] {
                let hook = hooks.join(name);
                std::fs::write(&hook, script).unwrap();
                std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            fixture
                .repo
                .config()
                .unwrap()
                .set_str("core.hooksPath", hooks.to_str().unwrap())
                .unwrap();
        }

        let args = if amend {
            &["commit", "--amend", "-m", AMENDED_MESSAGE][..]
        } else {
            &["commit", "-m", SECOND_MESSAGE][..]
        };
        let stock_output = git(&stock.path, args);
        let gv_output = gv_in(&gv.path, args);
        assert!(stock_output.status.success(), "{stock_output:?}");
        assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
        let rendered = String::from_utf8(gv_output.stdout).unwrap();
        assert!(!rendered.contains(HOOK_STDOUT), "{rendered}");
        let summary = if amend { "Amended commit " } else { "Created commit " };
        assert_eq!(rendered.matches(summary).count(), 1);
        assert_eq!(stock_output.stderr, [HOOK_STDOUT, HOOK_STDERR].concat().as_bytes());
        assert_eq!(gv_output.stderr, stock_output.stderr);
    }
}

fn identity(signature: &git2::Signature<'_>) -> (Vec<u8>, Vec<u8>, i64, i32) {
    let when = signature.when();
    (
        signature.name_bytes().to_vec(),
        signature.email_bytes().to_vec(),
        when.seconds(),
        when.offset_minutes(),
    )
}

fn index_tree(repo: &git2::Repository) -> git2::Oid {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index.write_tree().unwrap()
}

fn parents(commit: &git2::Commit<'_>) -> Vec<git2::Oid> {
    commit.parent_ids().collect()
}
