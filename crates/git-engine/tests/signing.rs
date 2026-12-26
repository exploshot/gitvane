use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use git_engine::{
    GitEnvironmentPolicy, create_commit, create_tag, get_signing_settings, set_global_signing_value,
};
use git2::Repository;
use shared_errors::Error;
use shared_types::{
    CommitRequest, DestructiveOperation, RebaseAction, Signature, TagAnnotation, TagCreateRequest,
};

const FILE: &str = "signed.txt";
const SIGNATURE: &str = "-----BEGIN PGP SIGNATURE-----\nfixture\n-----END PGP SIGNATURE-----\n";
const SCRIPT: &str = include_str!("fixtures/fake_signer.sh");

fn fixture() -> (tempfile::TempDir, Repository) {
    let (directory, repo) = test_support::repository();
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
    let output = test_support::test_process(&test_support::sibling_test(
        "global_signing_configuration_child",
    ))
    .args(["--ignored", "--nocapture"])
    .env("HOME", home.path())
    .env("XDG_CONFIG_HOME", &xdg)
    .env_remove("GIT_CONFIG_GLOBAL")
    .output()
    .expect("child");
    test_support::assert_one_test_ran(&output);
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

fn signed_history(signer_script: &str) -> (tempfile::TempDir, Repository, git2::Oid) {
    let (directory, repo) = fixture();
    let base = repo.head().expect("head").target().expect("base");
    let signer = directory.path().join("fake-gpg");
    std::fs::write(&signer, signer_script).expect("signer");
    let mut permissions = std::fs::metadata(&signer).expect("metadata").permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&signer, permissions).expect("executable");
    let mut config = repo.config().expect("config");
    config.set_str("user.name", "Signer").expect("name");
    config.set_str("user.email", "signer@example.test").expect("email");
    config.set_str("user.signingkey", "fixture-key").expect("key");
    config.set_str("gpg.program", signer.to_str().expect("program path")).expect("program");
    config.set_bool("commit.gpgsign", false).expect("unsigned history");
    let identity = git2::Signature::now("Signer", "signer@example.test").expect("identity");
    for name in ["first.txt", "second.txt"] {
        std::fs::write(directory.path().join(name), name).expect("file");
        let mut index = repo.index().expect("index");
        index.add_path(Path::new(name)).expect("stage");
        index.write().expect("index write");
        let tree = repo.find_tree(index.write_tree().expect("tree oid")).expect("tree");
        let parent = repo.head().expect("head").peel_to_commit().expect("parent");
        repo.commit(Some("HEAD"), &identity, &identity, name, &tree, &[&parent]).expect("commit");
    }
    (directory, repo, base)
}

fn reword_all(directory: &Path, repo: &Repository, base: git2::Oid) -> Result<(), Error> {
    let path = directory.to_str().expect("path");
    let head = repo.head().expect("head").target().expect("oid");
    let mut plan = git_engine::build_rebase_plan(path, &base.to_string(), &head.to_string())?;
    for step in &mut plan.steps {
        step.action = RebaseAction::Reword;
        step.message = Some("reworded".to_owned());
    }
    git_engine::execute_rebase_plan(
        path,
        plan,
        GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .map(drop)
}

#[test]
fn reworded_commits_are_signed_and_a_later_preview_counts_them() {
    let (directory, repo, base) = signed_history(SCRIPT);
    repo.config().expect("config").set_bool("commit.gpgsign", true).expect("signing");

    reword_all(directory.path(), &repo, base).expect("rebase");

    let mut walk = repo.revwalk().expect("walk");
    walk.push_head().expect("head");
    walk.hide(base).expect("base");
    let signed: Vec<bool> = walk
        .map(|oid| repo.find_commit(oid.expect("oid")).expect("commit"))
        .map(|commit| commit.header_field_bytes("gpgsig").is_ok())
        .collect();
    assert_eq!(signed, [true, true]);

    repo.config().expect("config").set_bool("commit.gpgsign", false).expect("signing off");
    let head = repo.head().expect("head").target().expect("oid");
    let preview = git_engine::preview_destructive_operation(
        directory.path().to_str().expect("path"),
        &DestructiveOperation::RewriteRange {
            upstream_oid: Some(base.to_string()),
            head_oid: head.to_string(),
        },
        &|| Ok(()),
    )
    .expect("preview");
    assert_eq!(preview.signatures_lost, 2);
}

#[test]
fn a_failed_signing_moves_no_branch() {
    let (directory, repo, base) = signed_history("#!/bin/sh\nexit 1\n");
    let before = repo.head().expect("head").target().expect("oid");
    repo.config().expect("config").set_bool("commit.gpgsign", true).expect("signing");

    let result = reword_all(directory.path(), &repo, base);

    assert!(result.is_err(), "{result:?}");
    assert_eq!(repo.head().expect("head").target(), Some(before));
}
