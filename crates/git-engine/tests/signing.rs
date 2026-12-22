use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use git_engine::{
    GitEnvironmentPolicy, create_commit, create_tag, get_signing_settings, set_global_signing_value,
};
use git2::Repository;
use shared_errors::Error;
use shared_types::{CommitRequest, Signature, TagAnnotation, TagCreateRequest};

const FILE: &str = "signed.txt";
const SIGNATURE: &str = "-----BEGIN PGP SIGNATURE-----\nfixture\n-----END PGP SIGNATURE-----\n";
const SCRIPT: &str = include_str!("fixtures/fake_signer.sh");
const AUTHOR_DATE: &str = "@1600000000 +0000";
const AUTHOR_TIMESTAMP: i64 = 1_600_000_000;
const HOOK_MARKER: &str = "pre-commit-ran";

fn fixture() -> (tempfile::TempDir, Repository) {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let signature = git2::Signature::now("Signer", "signer@example.test").expect("identity");
    std::fs::write(directory.path().join(FILE), "first\n").expect("file");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(FILE)).expect("stage");
    let tree = repo.find_tree(index.write_tree().expect("tree oid")).expect("tree");
    repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).expect("base");
    drop(tree);
    (directory, repo)
}

#[test]
fn signed_commit_and_tag_use_fixed_argv_and_record_signature() {
    let (directory, repo) = fixture();
    let signer = directory.path().join("fake-gpg");
    std::fs::write(&signer, SCRIPT).expect("signer");
    let mut permissions = std::fs::metadata(&signer).expect("metadata").permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&signer, permissions).expect("executable");
    let mut config = repo.config().expect("config");
    config.set_str("user.name", "Signer").expect("name");
    config.set_str("user.email", "signer@example.test").expect("email");
    config.set_str("user.signingkey", "fixture-key").expect("key");
    config.set_str("gpg.program", signer.to_str().expect("program path")).expect("program");
    config.set_bool("commit.gpgsign", true).expect("commit signing");
    config.set_bool("tag.gpgsign", true).expect("tag signing");
    std::fs::write(directory.path().join(FILE), "second\n").expect("file");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(FILE)).expect("stage");
    index.write().expect("index write");
    let request = CommitRequest {
        message: "signed".to_owned(),
        author: Signature {
            name: "Signer".to_owned(),
            email: "signer@example.test".to_owned(),
            timestamp: 1_700_000_000,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let path = directory.path().to_str().expect("path");
    let outcome =
        create_commit(path, &request, GitEnvironmentPolicy::ScrubInherited).expect("signed commit");
    assert_eq!(repo.head().expect("head").target().expect("oid").to_string(), outcome.commit_oid);
    let commit =
        repo.find_commit(repo.head().expect("head").target().expect("oid")).expect("commit");
    let odb = repo.odb().expect("odb");
    let raw = odb.read(commit.id()).expect("object");
    assert!(String::from_utf8_lossy(raw.data()).replace("\n ", "\n").contains(SIGNATURE));
    let tag = create_tag(
        path,
        &TagCreateRequest {
            tag_name: "signed-tag".to_owned(),
            target_oid: commit.id().to_string(),
            annotation: Some(TagAnnotation { message: "release".to_owned() }),
            sign: false,
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("signed tag");
    let odb = repo.odb().expect("odb");
    let raw = odb.read(git2::Oid::from_str(&tag.tag_oid).expect("tag oid")).expect("tag object");
    assert!(String::from_utf8_lossy(raw.data()).contains(SIGNATURE));
}

#[test]
fn signed_commit_runs_pre_commit_hook_and_honours_author_date() {
    let (directory, repo) = fixture();
    let signer = directory.path().join("fake-gpg");
    std::fs::write(&signer, SCRIPT).expect("signer");
    let mut permissions = std::fs::metadata(&signer).expect("metadata").permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&signer, permissions).expect("executable");
    let hook = directory.path().join(".git/hooks/pre-commit");
    std::fs::write(&hook, format!("#!/bin/sh\nprintf 'ran' > {HOOK_MARKER}\n")).expect("hook");
    let mut permissions = std::fs::metadata(&hook).expect("metadata").permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&hook, permissions).expect("executable");
    let mut config = repo.config().expect("config");
    config.set_str("user.name", "Signer").expect("name");
    config.set_str("user.email", "signer@example.test").expect("email");
    config.set_str("user.signingkey", "fixture-key").expect("key");
    config.set_str("gpg.program", signer.to_str().expect("program path")).expect("program");
    config.set_bool("commit.gpgsign", true).expect("commit signing");
    std::fs::write(directory.path().join(FILE), "second\n").expect("file");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(FILE)).expect("stage");
    index.write().expect("index write");
    let request = CommitRequest {
        message: "signed with hook".to_owned(),
        author: Signature {
            name: "Signer".to_owned(),
            email: "signer@example.test".to_owned(),
            timestamp: 1_700_000_000,
            offset_minutes: 0,
        },
        author_date: Some(AUTHOR_DATE.to_owned()),
        committer_date: None,
        no_verify: false,
    };
    let outcome = create_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("signed commit");
    assert_eq!(
        std::fs::read_to_string(directory.path().join(HOOK_MARKER)).expect("hook marker"),
        "ran"
    );
    let commit =
        repo.find_commit(git2::Oid::from_str(&outcome.commit_oid).expect("oid")).expect("commit");
    assert_eq!(commit.author().when().seconds(), AUTHOR_TIMESTAMP);
    let odb = repo.odb().expect("odb");
    let raw = odb.read(commit.id()).expect("object");
    assert!(String::from_utf8_lossy(raw.data()).replace("\n ", "\n").contains(SIGNATURE));
}

#[test]
fn missing_signer_is_typed_and_does_not_move_head() {
    let (directory, repo) = fixture();
    let before = repo.head().expect("head").target().expect("oid");
    let mut config = repo.config().expect("config");
    config.set_bool("commit.gpgsign", true).expect("signing");
    let missing = directory.path().join("missing-gpg");
    config.set_str("gpg.program", missing.to_str().expect("program path")).expect("program");
    std::fs::write(directory.path().join(FILE), "second\n").expect("file");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(FILE)).expect("stage");
    index.write().expect("index write");
    let request = CommitRequest {
        message: "signed".to_owned(),
        author: Signature {
            name: "Signer".to_owned(),
            email: "signer@example.test".to_owned(),
            timestamp: 1_700_000_000,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let result = create_commit(
        directory.path().to_str().expect("path"),
        &request,
        GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(matches!(result, Err(Error::Commit { .. })), "{result:?}");
    assert_eq!(repo.head().expect("head").target().expect("oid"), before);
}

#[test]
fn ssh_signed_commit_uses_fixed_argv() {
    let (directory, repo) = fixture();
    let signer = directory.path().join("fake-ssh-keygen");
    std::fs::write(&signer, include_str!("fixtures/fake_ssh_signer.sh")).expect("signer");
    let mut permissions = std::fs::metadata(&signer).expect("metadata").permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&signer, permissions).expect("executable");
    let mut config = repo.config().expect("config");
    config.set_str("user.name", "Signer").expect("name");
    config.set_str("user.email", "signer@example.test").expect("email");
    config.set_str("gpg.format", "ssh").expect("format");
    let key = directory.path().join("fixture-key");
    std::fs::write(&key, "fixture-key\n").expect("key file");
    config.set_str("user.signingkey", key.to_str().expect("key path")).expect("key");
    config.set_str("gpg.ssh.program", signer.to_str().expect("program path")).expect("program");
    config.set_bool("commit.gpgsign", true).expect("commit signing");
    std::fs::write(directory.path().join(FILE), "second\n").expect("file");
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(FILE)).expect("stage");
    index.write().expect("index write");
    let request = CommitRequest {
        message: "ssh signed".to_owned(),
        author: Signature {
            name: "Signer".to_owned(),
            email: "signer@example.test".to_owned(),
            timestamp: 1_700_000_000,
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
    .expect("signed commit");
    let odb = repo.odb().expect("odb");
    let raw = odb.read(git2::Oid::from_str(&outcome.commit_oid).expect("oid")).expect("object");
    assert!(String::from_utf8_lossy(raw.data()).contains("-----BEGIN SSH SIGNATURE-----"));
}

#[test]
fn global_signing_configuration_is_written_at_global_level() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(
        home.path().join(".gitconfig"),
        "[user]\n\tname = Signer\n\temail = signer@example.test\n\tsigningkey = visible-key\n[gpg]\n program = /visible/gpg\n[gpg \"ssh\"]\n program = /visible/ssh\n",
    )
    .expect("global config");
    let xdg = home.path().join("xdg");
    std::fs::create_dir_all(xdg.join("git")).expect("XDG config directory");
    std::fs::write(
        xdg.join("git/config"),
        "[user]\n signingkey = shadowed-key\n[gpg]\n program = /shadowed/gpg\n[gpg \"ssh\"]\n program = /shadowed/ssh\n",
    ).expect("shadowed config");
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--ignored",
            "--exact",
            "signing::global_signing_configuration_child",
            "--nocapture",
        ])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", &xdg)
        .env_remove("GIT_CONFIG_GLOBAL")
        .output()
        .expect("child");
    assert!(String::from_utf8_lossy(&output.stdout).lines().any(|line| line == "running 1 test"));
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "isolated global Git configuration"]
fn global_signing_configuration_child() {
    set_global_signing_value("gpg.format", "ssh").expect("format");
    set_global_signing_value("user.signingkey", "fixture-key").expect("key");
    set_global_signing_value("commit.gpgsign", "true").expect("commits");
    set_global_signing_value("tag.gpgsign", "true").expect("tags");
    assert!(matches!(
        set_global_signing_value("gpg.program", "../relative"),
        Err(Error::Signing { .. })
    ));
    set_global_signing_value("gpg.program", "/fixture/gpg").expect("gpg program");
    set_global_signing_value("gpg.ssh.program", "/fixture/ssh-keygen").expect("ssh program");
    let (directory, repo) = fixture();
    let mut config = repo.config().expect("config");
    config.set_str("user.signingkey", "local-key").expect("local key");
    let settings = get_signing_settings(
        Some(directory.path().to_str().expect("path")),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .expect("settings");
    assert_eq!(settings.global.key.as_deref(), Some("fixture-key"));
    assert!(settings.global.commit_sign);
    assert!(settings.global.tag_sign);
    assert_eq!(settings.global.gpg_program.as_deref(), Some("/fixture/gpg"));
    assert_eq!(settings.global.ssh_program.as_deref(), Some("/fixture/ssh-keygen"));
    let effective = settings.effective.expect("effective");
    assert_eq!(effective.key.value.as_deref(), Some("local-key"));
    assert_eq!(effective.key.level.as_deref(), Some("local"));
    assert_eq!(effective.format.level.as_deref(), Some("global"));
    for key in ["user.signingkey", "gpg.program", "gpg.ssh.program"] {
        set_global_signing_value(key, "").expect("reset every global definition");
        for path in [
            std::path::PathBuf::from(std::env::var_os("HOME").expect("home")).join(".gitconfig"),
            std::path::PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").expect("xdg"))
                .join("git/config"),
        ] {
            let config = git2::Config::open(&path).expect("global config file");
            assert!(
                matches!(config.get_entry(key), Err(error) if error.code() == git2::ErrorCode::NotFound)
            );
        }
        set_global_signing_value(key, "").expect("reset is idempotent");
    }
    assert_eq!(config.get_string("user.signingkey").expect("local key"), "local-key");
    let settings = get_signing_settings(
        Some(directory.path().to_str().expect("path")),
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )
    .expect("reset settings");
    assert!(settings.global.key.is_none());
    assert!(settings.global.gpg_program.is_none());
    assert!(settings.global.ssh_program.is_none());
    assert_eq!(settings.effective.expect("effective").key.value.as_deref(), Some("local-key"));
}

#[test]
fn absent_global_configuration_loads_as_unset_and_is_created_on_write() {
    let home = tempfile::tempdir().expect("home");
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args(["--ignored", "--exact", "signing::absent_global_configuration_child", "--nocapture"])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("xdg"))
        .output()
        .expect("child");
    assert!(String::from_utf8_lossy(&output.stdout).lines().any(|line| line == "running 1 test"));
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(home.path().join(".gitconfig").is_file());
}

#[test]
#[ignore = "isolated global Git configuration"]
fn absent_global_configuration_child() {
    let settings = get_signing_settings(None, git_engine::GitEnvironmentPolicy::HonourCaller)
        .expect("settings");
    assert!(settings.global.key.is_none());
    assert!(!settings.global.commit_sign);
    assert!(settings.global.gpg_program.is_none());
    set_global_signing_value("gpg.format", "ssh").expect("write");
    let written = get_signing_settings(None, git_engine::GitEnvironmentPolicy::HonourCaller)
        .expect("written");
    assert_eq!(written.global.format, shared_types::SigningFormat::Ssh);
}

#[test]
fn missing_global_config_variable_target_is_written_and_read_back() {
    let home = tempfile::tempdir().expect("home");
    let target = home.path().join("custom").join("gitconfig");
    std::fs::create_dir_all(target.parent().expect("parent")).expect("directory");
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args(["--ignored", "--exact", "signing::missing_global_variable_child", "--nocapture"])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("xdg"))
        .env("GIT_CONFIG_GLOBAL", &target)
        .output()
        .expect("child");
    assert!(String::from_utf8_lossy(&output.stdout).lines().any(|line| line == "running 1 test"));
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(target.is_file());
    assert!(!home.path().join(".gitconfig").exists());
}

#[test]
#[ignore = "isolated global Git configuration"]
fn missing_global_variable_child() {
    set_global_signing_value("gpg.format", "ssh").expect("write");
    let written = get_signing_settings(None, git_engine::GitEnvironmentPolicy::HonourCaller)
        .expect("written");
    assert_eq!(written.global.format, shared_types::SigningFormat::Ssh);
}
