use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use git_engine::{
    GitEnvironmentPolicy, create_commit, create_tag, get_commit_identity, get_signing_settings,
    set_global_signing_value, set_local_config_value,
};
use git2::Repository;
use shared_errors::{Error, SettingsEditRejection};
use shared_types::{
    AgentRunId, CommitRequest, DestructiveOperation, RebaseAction, RebaseRecoveryEntry, Signature,
    SignatureLoss, TagAnnotation, TagCreateRequest, WorktreeId,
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

fn run_with_home(child: &str, home: &Path) {
    let output = test_support::test_process(&test_support::sibling_test(child))
        .args(["--ignored", "--nocapture"])
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("xdg"))
        .env_remove("GIT_CONFIG_GLOBAL")
        .output()
        .expect("child");
    test_support::assert_one_test_ran(&output);
}

fn unborn_identity_repository() -> (tempfile::TempDir, String) {
    let directory = tempfile::tempdir().expect("repository directory");
    Repository::init(directory.path()).expect("repository");
    std::fs::write(directory.path().join(FILE), "first\n").expect("file");
    let mut index = Repository::open(directory.path()).expect("open").index().expect("index");
    index.add_path(Path::new(FILE)).expect("stage");
    index.write().expect("index write");
    let path = directory.path().to_str().expect("path").to_owned();
    (directory, path)
}

#[test]
fn a_written_identity_signs_the_next_commit() {
    let home = tempfile::tempdir().expect("home");
    run_with_home("written_identity_child", home.path());
}

#[test]
#[ignore = "isolated global Git configuration"]
fn written_identity_child() {
    set_global_signing_value("user.name", "Written Person").expect("name");
    set_global_signing_value("user.email", "written@example.test").expect("email");
    let (_directory, path) = unborn_identity_repository();
    let identity = get_commit_identity(&path, GitEnvironmentPolicy::ScrubInherited)
        .expect("identity")
        .expect("configured identity");
    assert_eq!(identity.name, "Written Person");
    let request = CommitRequest {
        message: "first".to_owned(),
        author: Signature {
            name: identity.name,
            email: identity.email,
            timestamp: 1_700_000_000,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let outcome =
        create_commit(&path, &request, GitEnvironmentPolicy::ScrubInherited).expect("commit");
    let repo = Repository::open(&path).expect("open");
    let oid = git2::Oid::from_str(&outcome.commit_oid).expect("oid");
    let commit = repo.find_commit(oid).expect("commit object");
    assert_eq!(commit.committer().email().expect("committer"), "written@example.test");
}

#[test]
fn an_included_identity_is_shown_with_its_source_and_kept() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join("work.inc"), "[user]\n\tname = Included Person\n")
        .expect("included file");
    std::fs::write(home.path().join(".gitconfig"), "[include]\n\tpath = work.inc\n")
        .expect("global config");
    run_with_home("included_identity_child", home.path());
}

#[test]
#[ignore = "isolated global Git configuration"]
fn included_identity_child() {
    let (_directory, path) = unborn_identity_repository();
    let settings =
        get_signing_settings(Some(&path), GitEnvironmentPolicy::ScrubInherited).expect("settings");
    let name = settings.effective.expect("effective").name;
    assert_eq!(name.value.as_deref(), Some("Included Person"));
    assert!(name.level.expect("source").ends_with("work.inc"));
    assert!(matches!(
        set_global_signing_value("user.name", "Other Person"),
        Err(Error::SettingsEdit { reason: SettingsEditRejection::DefinedElsewhere, .. })
    ));
    let local = Path::new(&path).join(".git");
    std::fs::write(local.join("own.inc"), "[user]\n\temail = included@example.test\n")
        .expect("included file");
    let mut config = git2::Config::open(&local.join("config")).expect("local config");
    config.set_str("include.path", "own.inc").expect("include");
    assert!(matches!(
        set_local_config_value(&path, "user.email", "other@example.test", false),
        Err(Error::SettingsEdit { reason: SettingsEditRejection::DefinedElsewhere, .. })
    ));
    let settings = get_signing_settings(None, GitEnvironmentPolicy::ScrubInherited)
        .expect("settings after refusal");
    assert_eq!(settings.global.identity.name.as_deref(), Some("Included Person"));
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

const PLANTED: &str = "the user's own text\n";

fn plant(directory: &Path, names: &[String]) -> Vec<std::path::PathBuf> {
    let target = directory.join("link-target");
    std::fs::write(&target, PLANTED).expect("link target");
    let mut planted = vec![target.clone()];
    for (position, name) in names.iter().enumerate() {
        let path = directory.join(name);
        if position % 2 == 0 {
            std::fs::write(&path, PLANTED).expect("planted file");
        } else {
            std::os::unix::fs::symlink(&target, &path).expect("planted link");
        }
        planted.push(path);
    }
    planted
}

fn assert_planted_files_survive(planted: &[std::path::PathBuf]) {
    assert!(planted.len() > 1, "files must be planted");
    let lost: Vec<_> = planted
        .iter()
        .filter(|path| !std::fs::read_to_string(path).is_ok_and(|text| text == PLANTED))
        .collect();
    assert!(lost.is_empty(), "{lost:?}");
}

fn commit_everything(repo: &Repository, message: &str, parents: &[&git2::Commit<'_>]) -> git2::Oid {
    let signature = git2::Signature::now("Signer", "signer@example.test").expect("identity");
    let mut index = repo.index().expect("index");
    index.add_all([FILE, ".gitattributes"], git2::IndexAddOption::DEFAULT, None).expect("stage");
    index.write().expect("index write");
    let tree = repo.find_tree(index.write_tree().expect("tree oid")).expect("tree");
    repo.commit(None, &signature, &signature, message, &tree, parents).expect("commit")
}

#[test]
fn an_ssh_signature_leaves_the_files_of_the_worktree_alone() {
    const SIGNER: &str = "#!/bin/sh\nfor argument do payload=$argument; done\nprintf '%s\\n' \"$payload\" > signed-path\nprintf 'ssh fixture\\n' > \"$payload.sig\"\n";
    let (directory, repo) = fixture();
    let process = std::process::id();
    let planted = plant(
        directory.path(),
        &[
            format!(".gitvane-signer-payload-{process}"),
            format!(".gitvane-signer-payload-{process}.sig"),
            format!(".gitvane-signer-key-{process}"),
        ],
    );
    let signer = directory.path().join("fake-ssh-keygen");
    crate::common::script_fixture::write_executable(&signer, SIGNER);
    test_support::configure_identity(&repo, "Signer", "signer@example.test");
    let mut config = repo.config().expect("config");
    config.set_str("gpg.format", "ssh").expect("format");
    config.set_str("gpg.ssh.program", signer.to_str().expect("program path")).expect("program");
    config.set_str("user.signingkey", "key::ssh-ed25519 fixture").expect("key");
    let head = repo.head().expect("head").target().expect("oid");
    let tag = create_tag(
        directory.path().to_str().expect("path"),
        &TagCreateRequest {
            tag_name: "ssh-tag".to_owned(),
            target_oid: head.to_string(),
            annotation: Some(TagAnnotation { message: "release".to_owned() }),
            sign: true,
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("signed tag");
    let odb = repo.odb().expect("odb");
    let raw = odb.read(git2::Oid::from_str(&tag.tag_oid).expect("tag oid")).expect("tag object");
    assert!(String::from_utf8_lossy(raw.data()).ends_with("ssh fixture\n"));
    assert_planted_files_survive(&planted);
    let payload = std::fs::read_to_string(directory.path().join("signed-path")).expect("payload");
    let payload = Path::new(payload.trim_end());
    assert!(!payload.starts_with(directory.path()), "{}", payload.display());
    assert!(!payload.exists(), "the private directory must be gone");
}

#[test]
fn a_merge_driver_leaves_the_files_of_the_worktree_alone() {
    let (directory, repo) = fixture();
    let process = std::process::id();
    let planted = plant(
        directory.path(),
        &["O", "A", "B"].map(|side| format!(".merge_file_{process}-{side}")),
    );
    test_support::configure_identity(&repo, "Signer", "signer@example.test");
    let mut config = repo.config().expect("config");
    config.set_str("merge.fixture.driver", "cat %O %B >> %A").expect("driver");
    let base = repo.head().expect("head").peel_to_commit().expect("base");
    std::fs::write(directory.path().join(".gitattributes"), "* merge=fixture\n")
        .expect("attributes");
    let ours = commit_everything(&repo, "attributes", &[&base]);
    let ours = repo.find_commit(ours).expect("attributes commit");
    std::fs::write(directory.path().join(FILE), "theirs\n").expect("their file");
    let theirs = commit_everything(&repo, "theirs", &[&ours]);
    repo.reference("refs/heads/topic", theirs, true, "topic").expect("topic");
    std::fs::write(directory.path().join(FILE), "ours\n").expect("our file");
    let tip = commit_everything(&repo, "ours", &[&ours]);
    let branch = repo.head().expect("head").name().expect("branch").to_owned();
    repo.reference(&branch, tip, true, "ours").expect("branch");
    git_engine::start_merge(
        directory.path().to_str().expect("path"),
        "topic",
        false,
        None,
        GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    )
    .expect("driver merge");
    let merged = std::fs::read_to_string(directory.path().join(FILE)).expect("merged file");
    assert_eq!(merged, "ours\nfirst\ntheirs\n");
    assert_planted_files_survive(&planted);
    let left: Vec<_> = std::fs::read_dir(directory.path())
        .expect("worktree")
        .map(|entry| entry.expect("entry").file_name().into_string().expect("name"))
        .filter(|name| name.starts_with(".merge_file_"))
        .collect();
    assert_eq!(left.len(), planted.len() - 1, "{left:?}");
}

#[test]
fn a_rewrite_preview_names_the_signed_commits_with_and_without_signing() {
    let (directory, repo) = fixture();
    let base = repo.head().expect("head").target().expect("base");
    let identity = git2::Signature::now("Signer", "signer@example.test").expect("identity");
    let parent = repo.find_commit(base).expect("parent");
    let tree = parent.tree().expect("tree");
    let buffer = repo
        .commit_create_buffer(&identity, &identity, "signed", &tree, &[&parent])
        .expect("buffer");
    let content = std::str::from_utf8(&buffer).expect("utf-8");
    let head = repo.commit_signed(content, SIGNATURE.trim_end(), None).expect("signed commit");
    repo.head().expect("head").set_target(head, "signed").expect("move");
    for signing_configured in [false, true] {
        repo.config()
            .expect("config")
            .set_bool("commit.gpgsign", signing_configured)
            .expect("signing");

        let preview = git_engine::preview_destructive_operation(
            directory.path().to_str().expect("path"),
            &DestructiveOperation::RewriteRange {
                upstream_oid: Some(base.to_string()),
                head_oid: head.to_string(),
            },
            &|| Ok(()),
        )
        .expect("preview");

        let commits = usize::from(!signing_configured);
        assert_eq!(preview.signatures, SignatureLoss { commits });
    }
}

fn signed_rewrite_fixture() -> (tempfile::TempDir, Repository, git2::Oid) {
    let (directory, repo) = fixture();
    let base = repo.head().expect("head").target().expect("base");
    let signer = directory.path().join(".git/fake-gpg");
    let refusal = "#!/bin/sh\n[ -e \"$0.refuse\" ] && exit 1\n";
    std::fs::write(&signer, SCRIPT.replacen("#!/bin/sh\n", refusal, 1)).expect("signer");
    std::fs::set_permissions(&signer, std::fs::Permissions::from_mode(0o700)).expect("executable");
    let identity = git2::Signature::now("Other", "other@example.test").expect("identity");
    for name in ["first.txt", "second.txt"] {
        std::fs::write(directory.path().join(name), name).expect("file");
        let mut index = repo.index().expect("index");
        index.add_path(Path::new(name)).expect("stage");
        index.write().expect("index write");
        let tree = repo.find_tree(index.write_tree().expect("tree oid")).expect("tree");
        let parent = repo.head().expect("head").peel_to_commit().expect("parent");
        repo.commit(Some("HEAD"), &identity, &identity, name, &tree, &[&parent]).expect("commit");
    }
    let mut config = repo.config().expect("config");
    config.set_str("user.name", "Signer").expect("name");
    config.set_str("user.email", "signer@example.test").expect("email");
    config.set_str("user.signingkey", "fixture-key").expect("key");
    config.set_str("gpg.program", signer.to_str().expect("program path")).expect("program");
    config.set_bool("commit.gpgsign", true).expect("signing");
    (directory, repo, base)
}

fn reword_all(
    directory: &Path,
    repo: &Repository,
    base: git2::Oid,
) -> Result<shared_types::RebaseExecution, Error> {
    let path = directory.to_str().expect("path");
    let head = repo.head().expect("head").target().expect("oid");
    let mut plan = git_engine::build_rebase_plan(path, &base.to_string(), &head.to_string())?;
    for step in &mut plan.steps {
        step.action = RebaseAction::Reword;
        step.message = Some("reworded\n".to_owned());
    }
    git_engine::execute_rebase_plan(
        path,
        plan,
        GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
}

fn assert_rewritten_and_signed(repo: &Repository, base: git2::Oid) {
    let mut walk = repo.revwalk().expect("walk");
    walk.push_head().expect("head");
    walk.hide(base).expect("base");
    let commits: Vec<_> =
        walk.map(|oid| repo.find_commit(oid.expect("oid")).expect("commit")).collect();
    assert_eq!(commits.len(), 2);
    for commit in commits {
        assert!(commit.header_field_bytes("gpgsig").is_ok(), "{}", commit.id());
        assert_eq!(commit.message().expect("message"), "reworded\n");
        assert_eq!(commit.author().name().expect("author"), "Other");
        assert_eq!(commit.committer().name().expect("committer"), "Signer");
    }
}

#[test]
fn a_planned_rebase_signs_with_the_configuration_of_the_source_repository() {
    let (directory, repo, base) = signed_rewrite_fixture();

    reword_all(directory.path(), &repo, base).expect("rebase");

    assert_rewritten_and_signed(&repo, base);
}

#[test]
fn a_refused_signature_moves_nothing_and_continue_signs() {
    let (directory, repo, base) = signed_rewrite_fixture();
    let refuse = directory.path().join(".git/fake-gpg.refuse");
    std::fs::write(&refuse, "").expect("refuse");
    let before = repo.head().expect("head").target().expect("oid");
    let path = directory.path().to_str().expect("path");

    let refused = reword_all(directory.path(), &repo, base);

    assert!(matches!(refused, Err(Error::Commit { .. })), "{refused:?}");
    assert_eq!(repo.head().expect("head").target(), Some(before));
    let mut entries = git_engine::list_rebase_recoveries(path).expect("recoveries").entries;
    assert_eq!(entries.len(), 1);
    let Some(RebaseRecoveryEntry::Available(recovery)) = entries.pop() else {
        panic!("the rebase is not offered again");
    };
    assert!(recovery.can_continue);
    std::fs::remove_file(refuse).expect("allow");

    git_engine::continue_rebase_plan(
        path,
        recovery.execution.pause.expect("pause"),
        GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("continue");

    assert_rewritten_and_signed(&repo, base);
}

#[test]
fn a_signed_commit_above_an_agent_commit_is_signed_again_or_refuses_the_publication() {
    let (directory, repo) = fixture();
    let signer = directory.path().join("fake-gpg");
    std::fs::write(&signer, SCRIPT).expect("signer");
    std::fs::set_permissions(&signer, std::fs::Permissions::from_mode(0o700)).expect("executable");
    let mut config = repo.config().expect("config");
    config.set_str("user.name", "Signer").expect("name");
    config.set_str("user.email", "signer@example.test").expect("email");
    config.set_str("user.signingkey", "fixture-key").expect("key");
    let path = directory.path().to_str().expect("repository path");
    let identity = git_engine::create_agent_worktree(
        path,
        AgentRunId::from_bytes([7; 16]),
        WorktreeId::from_bytes([8; 16]),
    )
    .expect("agent worktree");
    let worktree = Repository::open(&identity.canonical_path).expect("worktree");
    let base = worktree.head().expect("head").peel_to_commit().expect("base commit");
    let tree = base.tree().expect("tree");
    let agent = git2::Signature::new(
        "Agent",
        "gitvane-agent@localhost",
        &git2::Time::new(1_700_000_000, 0),
    )
    .expect("agent identity");
    let below =
        worktree.commit(None, &agent, &agent, "agent", &tree, &[&base]).expect("agent commit");
    let below = worktree.find_commit(below).expect("agent commit");
    let person =
        git2::Signature::new("Signer", "signer@example.test", &git2::Time::new(1_700_000_100, 0))
            .expect("identity");
    let buffer = worktree
        .commit_create_buffer(&person, &person, "signed on top", &tree, &[&below])
        .expect("commit buffer");
    let content = buffer.as_str().expect("utf8 commit").replacen("\n\n", "\nx-kept yes\n\n", 1);
    let signed = worktree.commit_signed(&content, SIGNATURE, None).expect("signed commit");
    worktree.set_head_detached(signed).expect("head");
    let base = base.id().to_string();
    let adopt = || {
        git_engine::adopt_agent_commits(
            path,
            &identity,
            &base,
            0,
            GitEnvironmentPolicy::ScrubInherited,
        )
    };

    let missing = directory.path().join("missing-signer");
    config.set_str("gpg.program", missing.to_str().expect("program path")).expect("program");
    let refused = adopt();
    assert!(
        matches!(
            &refused,
            Err(Error::AgentCommitSignatureRefused { commit }) if *commit == signed.to_string()
        ),
        "{refused:?}"
    );
    assert_eq!(worktree.head().expect("head").target(), Some(signed));

    config.set_str("gpg.program", signer.to_str().expect("program path")).expect("program");
    let tip = git2::Oid::from_str(&adopt().expect("adopted")).expect("tip oid");
    let tip = repo.find_commit(tip).expect("tip");
    assert_ne!(tip.id(), signed);
    assert!(tip.header_field_bytes("gpgsig").is_ok());
    assert_eq!(
        tip.header_field_bytes("x-kept").expect("kept header").as_str().expect("utf8"),
        "yes"
    );
    assert_eq!(tip.committer().when().seconds(), 1_700_000_100);
    let adopted = tip.parent(0).expect("adopted agent commit");
    assert_eq!(adopted.committer().email(), Ok("signer@example.test"));
    assert_eq!(adopted.committer().when().seconds(), 1_700_000_000);
}
