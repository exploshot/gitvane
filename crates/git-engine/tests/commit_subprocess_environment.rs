use std::{path::Path, process::Command};

use git_engine::{
    GitEnvironmentPolicy, amend_commit, create_commit, revert_commit, run_native_rebase,
    start_merge,
};
#[cfg(unix)]
use git2::Config;
use git2::{Oid, Repository, Signature, Time, build::CheckoutBuilder};
use shared_types::{CommitRequest, RevertRequest, Signature as RequestSignature};

const CHILD_CASE: &str = "GITVANE_COMMIT_SUBPROCESS_ENVIRONMENT_CASE";
const CONFIGURED_NAME: &str = "Repository User";
const CONFIGURED_EMAIL: &str = "repository@example.test";
const POISON_NAME: &str = "Daemon User";
const POISON_EMAIL: &str = "daemon@example.test";
const POISON_DATE: &str = "2009-02-13T23:31:30 +0000";
const POISON_TIMESTAMP: i64 = 1_234_567_890;
const FIXTURE_TIMESTAMP: i64 = 1_000_000_000;
const CURRENT_TIMESTAMP_FLOOR: i64 = 1_700_000_000;
const PATH: &str = "fixture.txt";
const CONFIG_COUNT_CASE: &str = "config-count";
const CONFIG_PARAMETERS_CASE: &str = "config-parameters";
#[cfg(unix)]
const HOOK_MARKER: &str = "hook-ran";
const CONFIG_OVERRIDE_COUNT: &str = "3";
const DISABLED_HOOKS_PATH: &str = "/dev/null";
#[cfg(unix)]
const EMAIL_CASE: &str = "email";
#[cfg(unix)]
const GLOBAL_CONFIG_CASE: &str = "global-config";
#[cfg(unix)]
const SYSTEM_IDENTITY_CASE: &str = "system-identity";
#[cfg(unix)]
const SYSTEM_HOOK_CASE: &str = "system-hook";
#[cfg(unix)]
const SYSTEM_OVERRIDE_HOOK_CASE: &str = "system-override-hook";
#[cfg(unix)]
const SYSTEM_HOOK_MARKER: &str = "system-hook-ran";
#[cfg(unix)]
const SYSTEM_CONFIG_PATH: &str = "GITVANE_TEST_SYSTEM_CONFIG";
#[cfg(unix)]
const REAL_GIT_PATH: &str = "GITVANE_TEST_REAL_GIT";

fn poisoned_child(test: &str, case: &str) {
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command
        .args(["--exact", test, "--nocapture"])
        .env(CHILD_CASE, case)
        .env("GIT_AUTHOR_NAME", POISON_NAME)
        .env("GIT_AUTHOR_EMAIL", POISON_EMAIL)
        .env("GIT_AUTHOR_DATE", POISON_DATE)
        .env("GIT_COMMITTER_NAME", POISON_NAME)
        .env("GIT_COMMITTER_EMAIL", POISON_EMAIL)
        .env("GIT_COMMITTER_DATE", POISON_DATE);
    if case == CONFIG_COUNT_CASE {
        command
            .env("GIT_CONFIG_COUNT", CONFIG_OVERRIDE_COUNT)
            .env("GIT_CONFIG_KEY_0", "user.name")
            .env("GIT_CONFIG_VALUE_0", POISON_NAME)
            .env("GIT_CONFIG_KEY_1", "user.email")
            .env("GIT_CONFIG_VALUE_1", POISON_EMAIL)
            .env("GIT_CONFIG_KEY_2", "core.hooksPath")
            .env("GIT_CONFIG_VALUE_2", DISABLED_HOOKS_PATH);
    }
    if case == CONFIG_PARAMETERS_CASE {
        command.env(
            "GIT_CONFIG_PARAMETERS",
            "'user.name=Daemon User' 'user.email=daemon@example.test' 'core.hooksPath=/dev/null'",
        );
    }
    let output = command.output().expect("child execution");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
fn isolated_child(test: &str, case: &str) {
    let directory = tempfile::tempdir().expect("isolated home");
    let home = directory.path();
    let marker = home.join(HOOK_MARKER);
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command
        .args(["--exact", test, "--nocapture"])
        .env(CHILD_CASE, case)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("GIT_CONFIG_SYSTEM")
        .env_remove("GIT_AUTHOR_NAME")
        .env_remove("GIT_AUTHOR_EMAIL")
        .env_remove("GIT_COMMITTER_NAME")
        .env_remove("GIT_COMMITTER_EMAIL");
    if case == EMAIL_CASE {
        command.env("EMAIL", POISON_EMAIL);
    } else {
        let hooks = home.join("hooks");
        std::fs::create_dir_all(&hooks).expect("global hooks directory");
        let hook = hooks.join("pre-commit");
        crate::common::script_fixture::write_executable(
            &hook,
            &format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display()),
        );
        std::fs::write(
            home.join(".gitconfig"),
            format!(
                "[user]\n\tname = {CONFIGURED_NAME}\n\temail = {CONFIGURED_EMAIL}\n[core]\n\thooksPath = {}\n",
                hooks.display()
            ),
        )
        .expect("user global config");
        let poison = home.join("daemon.gitconfig");
        std::fs::write(
            &poison,
            format!(
                "[user]\n\tname = {POISON_NAME}\n\temail = {POISON_EMAIL}\n[core]\n\thooksPath = {DISABLED_HOOKS_PATH}\n"
            ),
        )
        .expect("daemon global config");
        command
            .env_remove("EMAIL")
            .env("GIT_CONFIG_GLOBAL", poison)
            .env("GITVANE_GLOBAL_HOOK_MARKER", marker);
    }
    let output = command.output().expect("isolated child execution");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
fn system_child(test: &str, case: &str) {
    let directory = tempfile::tempdir().expect("isolated system config");
    let system_config = directory.path().join("system.gitconfig");
    let marker = directory.path().join(SYSTEM_HOOK_MARKER);
    let hooks = directory.path().join("hooks");
    std::fs::create_dir_all(&hooks).expect("system hooks directory");
    let hook = hooks.join("pre-commit");
    crate::common::script_fixture::write_executable(
        &hook,
        &format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display()),
    );
    let config = if case == SYSTEM_IDENTITY_CASE {
        format!("[user]\n\tname = {POISON_NAME}\n\temail = {POISON_EMAIL}\n")
    } else if case == SYSTEM_OVERRIDE_HOOK_CASE {
        format!("[core]\n\thooksPath = {DISABLED_HOOKS_PATH}\n")
    } else {
        format!("[core]\n\thooksPath = {}\n", hooks.display())
    };
    std::fs::write(&system_config, config).expect("system config");
    let real_git = Command::new("which").arg("git").output().expect("locate git");
    assert!(real_git.status.success());
    let real_git = String::from_utf8(real_git.stdout).expect("git path");
    let shim = directory.path().join("git");
    crate::common::script_fixture::write_executable(
        &shim,
        "#!/bin/sh\nif [ \"$3\" = commit ] && [ -n \"$GITVANE_TEST_SYSTEM_CONFIG\" ]; then GIT_CONFIG_SYSTEM=\"$GITVANE_TEST_SYSTEM_CONFIG\"; export GIT_CONFIG_SYSTEM; fi\nexec \"$GITVANE_TEST_REAL_GIT\" \"$@\"\n",
    );
    let original_path = std::env::var_os("PATH").expect("PATH");
    let mut paths = vec![directory.path().to_path_buf()];
    paths.extend(std::env::split_paths(&original_path));
    let path = std::env::join_paths(paths).expect("shim PATH");
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command
        .args(["--exact", test, "--nocapture"])
        .env(CHILD_CASE, case)
        .env("HOME", directory.path())
        .env("XDG_CONFIG_HOME", directory.path())
        .env("PATH", path)
        .env(REAL_GIT_PATH, real_git.trim())
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("GIT_AUTHOR_NAME")
        .env_remove("GIT_AUTHOR_EMAIL")
        .env_remove("GIT_COMMITTER_NAME")
        .env_remove("GIT_COMMITTER_EMAIL")
        .env_remove("EMAIL");
    if case == SYSTEM_IDENTITY_CASE || case == SYSTEM_OVERRIDE_HOOK_CASE {
        command.env("GIT_CONFIG_SYSTEM", &system_config).env_remove("GIT_CONFIG_NOSYSTEM");
    } else {
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_SYSTEM")
            .env(SYSTEM_CONFIG_PATH, &system_config)
            .env("GITVANE_SYSTEM_HOOK_MARKER", &marker);
    }
    let output = command.output().expect("system config child");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn commit_ignores_daemon_system_identity() {
    if std::env::var_os(CHILD_CASE).is_none() {
        system_child(
            "commit_subprocess_environment::commit_ignores_daemon_system_identity",
            SYSTEM_IDENTITY_CASE,
        );
        return;
    }
    let (directory, repository) = fixture();
    let base = commit(&repository, "base");
    let mut config = Config::open(&repository.path().join("config")).expect("local config");
    config.remove("user.name").expect("remove repository name");
    config.remove("user.email").expect("remove repository email");
    config.set_bool("user.useConfigOnly", true).expect("require configured identity");
    drop(config);
    std::fs::write(directory.path().join(PATH), "next").expect("write change");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage change");
    index.write().expect("write index");
    let request = CommitRequest {
        message: "request commit".to_owned(),
        author: RequestSignature {
            name: CONFIGURED_NAME.to_owned(),
            email: CONFIGURED_EMAIL.to_owned(),
            timestamp: FIXTURE_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    assert!(
        create_commit(
            directory.path().to_str().expect("path"),
            &request,
            GitEnvironmentPolicy::ScrubInherited
        )
        .is_err()
    );
    assert_eq!(repository.head().expect("head").target(), Some(base));
}

#[cfg(unix)]
#[test]
fn commit_honors_system_configured_hook_despite_daemon_nosystem() {
    if std::env::var_os(CHILD_CASE).is_none() {
        system_child(
            "commit_subprocess_environment::commit_honors_system_configured_hook_despite_daemon_nosystem",
            SYSTEM_HOOK_CASE,
        );
        return;
    }
    let (directory, repository) = fixture();
    commit(&repository, "base");
    std::fs::write(directory.path().join(PATH), "next").expect("write change");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage change");
    index.write().expect("write index");
    let request = CommitRequest {
        message: "request commit".to_owned(),
        author: RequestSignature {
            name: CONFIGURED_NAME.to_owned(),
            email: CONFIGURED_EMAIL.to_owned(),
            timestamp: FIXTURE_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    create_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("commit with system hook");
    let marker = std::env::var_os("GITVANE_SYSTEM_HOOK_MARKER").expect("system hook marker");
    assert_eq!(std::fs::read_to_string(marker).expect("system hook ran"), "ran");
}

#[cfg(unix)]
#[test]
fn commit_ignores_daemon_system_hooks_path() {
    if std::env::var_os(CHILD_CASE).is_none() {
        system_child(
            "commit_subprocess_environment::commit_ignores_daemon_system_hooks_path",
            SYSTEM_OVERRIDE_HOOK_CASE,
        );
        return;
    }
    let (directory, repository) = fixture();
    commit(&repository, "base");
    let hook = repository.path().join("hooks/pre-commit");
    let marker = directory.path().join(HOOK_MARKER);
    crate::common::script_fixture::write_executable(
        &hook,
        &format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display()),
    );
    std::fs::write(directory.path().join(PATH), "next").expect("write change");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage change");
    index.write().expect("write index");
    let request = CommitRequest {
        message: "request commit".to_owned(),
        author: RequestSignature {
            name: CONFIGURED_NAME.to_owned(),
            email: CONFIGURED_EMAIL.to_owned(),
            timestamp: FIXTURE_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    create_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("commit with repository hook");
    assert_eq!(std::fs::read_to_string(marker).expect("repository hook ran"), "ran");
}

#[cfg(unix)]
#[test]
fn commit_does_not_use_daemon_email_without_repository_email() {
    if std::env::var_os(CHILD_CASE).is_none() {
        isolated_child(
            "commit_subprocess_environment::commit_does_not_use_daemon_email_without_repository_email",
            EMAIL_CASE,
        );
        return;
    }
    let (directory, repository) = fixture();
    let base = commit(&repository, "base");
    Config::open(&repository.path().join("config"))
        .expect("local config")
        .remove("user.email")
        .expect("remove repository email");
    std::fs::write(directory.path().join(PATH), "next").expect("write change");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage change");
    index.write().expect("write index");
    let request = CommitRequest {
        message: "request commit".to_owned(),
        author: RequestSignature {
            name: CONFIGURED_NAME.to_owned(),
            email: CONFIGURED_EMAIL.to_owned(),
            timestamp: FIXTURE_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    match create_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    ) {
        Ok(outcome) => {
            let created = repository
                .find_commit(Oid::from_str(&outcome.commit_oid).expect("commit oid"))
                .expect("created commit");
            assert_ne!(created.committer().email().ok(), Some(POISON_EMAIL));
        }
        Err(_) => assert_eq!(repository.head().expect("head").target(), Some(base)),
    }
}

#[cfg(unix)]
#[test]
fn commit_uses_user_global_config_and_hook_instead_of_daemon_global_config() {
    if std::env::var_os(CHILD_CASE).is_none() {
        isolated_child(
            "commit_subprocess_environment::commit_uses_user_global_config_and_hook_instead_of_daemon_global_config",
            GLOBAL_CONFIG_CASE,
        );
        return;
    }
    let (directory, repository) = fixture();
    commit(&repository, "base");
    let mut config = Config::open(&repository.path().join("config")).expect("local config");
    config.remove("user.name").expect("remove repository name");
    config.remove("user.email").expect("remove repository email");
    drop(config);
    std::fs::write(directory.path().join(PATH), "next").expect("write change");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage change");
    index.write().expect("write index");
    let request = CommitRequest {
        message: "request commit".to_owned(),
        author: RequestSignature {
            name: CONFIGURED_NAME.to_owned(),
            email: CONFIGURED_EMAIL.to_owned(),
            timestamp: FIXTURE_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let outcome = create_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("commit with user global config");
    let oid = Oid::from_str(&outcome.commit_oid).expect("commit oid");
    assert_configured_commit(&repository, oid, false);
    let marker = std::env::var_os("GITVANE_GLOBAL_HOOK_MARKER").expect("hook marker");
    assert_eq!(std::fs::read_to_string(marker).expect("user global hook ran"), "ran");
}

#[cfg(unix)]
fn assert_config_environment_is_scrubbed() {
    let (directory, repository) = fixture();
    commit(&repository, "base");
    let hooks = directory.path().join("custom-hooks");
    std::fs::create_dir_all(&hooks).expect("custom hooks directory");
    repository
        .config()
        .expect("repository config")
        .set_str("core.hooksPath", hooks.to_str().expect("hooks path"))
        .expect("configured hooks path");
    let hook = hooks.join("pre-commit");
    let marker = directory.path().join(HOOK_MARKER);
    crate::common::script_fixture::write_executable(
        &hook,
        &format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display()),
    );
    std::fs::write(directory.path().join(PATH), "next").expect("write change");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage change");
    index.write().expect("write index");
    let request = CommitRequest {
        message: "request commit".to_owned(),
        author: RequestSignature {
            name: CONFIGURED_NAME.to_owned(),
            email: CONFIGURED_EMAIL.to_owned(),
            timestamp: FIXTURE_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let outcome = create_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("request commit with repository hook");
    let oid = Oid::from_str(&outcome.commit_oid).expect("commit oid");
    assert_configured_commit(&repository, oid, false);
    assert_eq!(std::fs::read_to_string(marker).expect("repository hook ran"), "ran");
}

#[cfg(unix)]
#[test]
fn commit_ignores_daemon_config_count_and_runs_repository_hook() {
    if std::env::var_os(CHILD_CASE).is_none() {
        poisoned_child(
            "commit_subprocess_environment::commit_ignores_daemon_config_count_and_runs_repository_hook",
            CONFIG_COUNT_CASE,
        );
        return;
    }
    assert_config_environment_is_scrubbed();
}

#[cfg(unix)]
#[test]
fn commit_ignores_daemon_config_parameters_and_runs_repository_hook() {
    if std::env::var_os(CHILD_CASE).is_none() {
        poisoned_child(
            "commit_subprocess_environment::commit_ignores_daemon_config_parameters_and_runs_repository_hook",
            CONFIG_PARAMETERS_CASE,
        );
        return;
    }
    assert_config_environment_is_scrubbed();
}

fn fixture() -> (tempfile::TempDir, Repository) {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("fixture repository");
    let mut config = repository.config().expect("repository config");
    config.set_str("user.name", CONFIGURED_NAME).expect("configured name");
    config.set_str("user.email", CONFIGURED_EMAIL).expect("configured email");
    drop(config);
    (directory, repository)
}

fn commit(repository: &Repository, content: &str) -> Oid {
    commit_at(repository, PATH, content)
}

fn commit_at(repository: &Repository, path: &str, content: &str) -> Oid {
    std::fs::write(repository.workdir().expect("workdir").join(path), content)
        .expect("write fixture");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(path)).expect("stage fixture");
    index.write().expect("write index");
    let tree = repository.find_tree(index.write_tree().expect("tree id")).expect("tree");
    let signature =
        Signature::new(CONFIGURED_NAME, CONFIGURED_EMAIL, &Time::new(FIXTURE_TIMESTAMP, 0))
            .expect("signature");
    let parent = repository.head().ok().map(|head| head.peel_to_commit().expect("parent"));
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            content,
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .expect("fixture commit")
}

fn assert_configured_commit(repository: &Repository, oid: Oid, author_is_current: bool) {
    let commit = repository.find_commit(oid).expect("result commit");
    assert_eq!(commit.committer().name().expect("committer name"), CONFIGURED_NAME);
    assert_eq!(commit.committer().email().expect("committer email"), CONFIGURED_EMAIL);
    assert_ne!(commit.committer().when().seconds(), POISON_TIMESTAMP);
    assert!(commit.committer().when().seconds() >= CURRENT_TIMESTAMP_FLOOR);
    if author_is_current {
        assert_eq!(commit.author().name().expect("author name"), CONFIGURED_NAME);
        assert_eq!(commit.author().email().expect("author email"), CONFIGURED_EMAIL);
        assert_ne!(commit.author().when().seconds(), POISON_TIMESTAMP);
        assert!(commit.author().when().seconds() >= CURRENT_TIMESTAMP_FLOOR);
    }
}

#[test]
fn commit_uses_request_author_and_configured_committer() {
    if std::env::var_os(CHILD_CASE).is_none() {
        poisoned_child(
            "commit_subprocess_environment::commit_uses_request_author_and_configured_committer",
            "commit",
        );
        return;
    }
    let (directory, repository) = fixture();
    commit(&repository, "base");
    std::fs::write(directory.path().join(PATH), "next").expect("write change");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage change");
    index.write().expect("write index");
    let request = CommitRequest {
        message: "request commit".to_owned(),
        author: RequestSignature {
            name: CONFIGURED_NAME.to_owned(),
            email: CONFIGURED_EMAIL.to_owned(),
            timestamp: FIXTURE_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let outcome = create_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("request commit");
    let created = repository
        .find_commit(Oid::from_str(&outcome.commit_oid).expect("commit oid"))
        .expect("created commit");
    assert_eq!(created.author().name().expect("author name"), CONFIGURED_NAME);
    assert_eq!(created.author().email().expect("author email"), CONFIGURED_EMAIL);
    assert_eq!(created.author().when().seconds(), FIXTURE_TIMESTAMP);
    assert_configured_commit(&repository, created.id(), false);
}

#[test]
fn amend_preserves_author_and_uses_configured_committer() {
    if std::env::var_os(CHILD_CASE).is_none() {
        poisoned_child(
            "commit_subprocess_environment::amend_preserves_author_and_uses_configured_committer",
            "amend",
        );
        return;
    }
    let (directory, repository) = fixture();
    commit(&repository, "base");
    std::fs::write(directory.path().join(PATH), "amended").expect("write change");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(PATH)).expect("stage change");
    index.write().expect("write index");
    let request = CommitRequest {
        message: "amended commit".to_owned(),
        author: RequestSignature {
            name: CONFIGURED_NAME.to_owned(),
            email: CONFIGURED_EMAIL.to_owned(),
            timestamp: FIXTURE_TIMESTAMP,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let outcome = amend_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("amend");
    let amended = Oid::from_str(&outcome.commit_oid).expect("amended oid");
    assert_configured_commit(&repository, amended, false);
    assert_eq!(
        repository.find_commit(amended).expect("amended commit").author().when().seconds(),
        FIXTURE_TIMESTAMP
    );
}

#[test]
fn merge_uses_repository_identity_and_current_dates() {
    if std::env::var_os(CHILD_CASE).is_none() {
        poisoned_child(
            "commit_subprocess_environment::merge_uses_repository_identity_and_current_dates",
            "merge",
        );
        return;
    }
    let (directory, repository) = fixture();
    commit(&repository, "base");
    let base_ref = repository.head().expect("head").name().expect("head name").to_owned();
    let base = repository.head().expect("head").target().expect("base oid");
    repository
        .branch("side", &repository.find_commit(base).expect("base"), false)
        .expect("side branch");
    commit_at(&repository, "main.txt", "main");
    repository.set_head("refs/heads/side").expect("side head");
    repository.checkout_head(Some(CheckoutBuilder::new().force())).expect("side checkout");
    commit(&repository, "side");
    repository.set_head(&base_ref).expect("main head");
    repository.checkout_head(Some(CheckoutBuilder::new().force())).expect("main checkout");
    let outcome = start_merge(
        directory.path().to_str().expect("path"),
        "side",
        true,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("merge");
    assert_configured_commit(
        &repository,
        Oid::from_str(&outcome.head_oid).expect("merge oid"),
        true,
    );
}

#[test]
fn revert_uses_repository_identity_and_current_dates() {
    if std::env::var_os(CHILD_CASE).is_none() {
        poisoned_child(
            "commit_subprocess_environment::revert_uses_repository_identity_and_current_dates",
            "revert",
        );
        return;
    }
    let (directory, repository) = fixture();
    commit(&repository, "base");
    let target = commit(&repository, "change");
    let result = revert_commit(
        directory.path().to_str().expect("path"),
        &RevertRequest { commit_oid: target.to_string(), mainline_parent_index: None },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("revert");
    assert_configured_commit(
        &repository,
        Oid::from_str(&result.commit_oid).expect("revert oid"),
        true,
    );
}

#[test]
fn native_rebase_uses_repository_committer_and_current_date() {
    if std::env::var_os(CHILD_CASE).is_none() {
        poisoned_child(
            "commit_subprocess_environment::native_rebase_uses_repository_committer_and_current_date",
            "rebase",
        );
        return;
    }
    let (directory, repository) = fixture();
    let base = commit(&repository, "base");
    repository
        .branch("topic", &repository.find_commit(base).expect("base"), false)
        .expect("topic branch");
    let upstream = commit_at(&repository, "upstream.txt", "upstream");
    repository.set_head("refs/heads/topic").expect("topic head");
    repository.checkout_head(Some(CheckoutBuilder::new().force())).expect("topic checkout");
    let topic = commit(&repository, "topic");
    let result = run_native_rebase(
        directory.path().to_str().expect("path"),
        &upstream.to_string(),
        &topic.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("native rebase");
    let replayed = repository.head().expect("head").target().expect("replayed oid");
    assert_ne!(replayed, topic);
    assert_eq!(result.applied_step_count, 1);
    assert_configured_commit(&repository, replayed, false);
    assert_eq!(
        repository.find_commit(replayed).expect("replayed commit").author().when().seconds(),
        FIXTURE_TIMESTAMP
    );
}
