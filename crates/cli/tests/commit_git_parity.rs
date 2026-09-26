mod common;

use common::{gv_in, repository, AUTHOR, EMAIL};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

const AMENDED_MESSAGE: &str = "corrected message";
const SECOND_FILE: &str = "second.txt";
const SECOND_CONTENT: &str = "second commit\n";
const SECOND_MESSAGE: &str = "second commit";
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
    assert_eq!(stock.repo.index().unwrap().write_tree().unwrap(), stock_before.tree_id());
    assert_eq!(gv.repo.index().unwrap().write_tree().unwrap(), gv_before.tree_id());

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
    assert_eq!(stock.repo.index().unwrap().write_tree().unwrap(), stock_after.tree_id());
    assert_eq!(gv.repo.index().unwrap().write_tree().unwrap(), gv_after.tree_id());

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
    let stock_index = stock.repo.index().unwrap().write_tree().unwrap();
    let gv_index = gv.repo.index().unwrap().write_tree().unwrap();

    let stock_output = git(&stock.path, &["commit", "--amend", "-m", AMENDED_MESSAGE]);
    let gv_output = gv_in(&gv.path, ["commit", "--amend", "-m", AMENDED_MESSAGE]);
    assert_eq!(stock_output.status.code(), Some(1), "{stock_output:?}");
    assert_eq!(gv_output.status.code(), stock_output.status.code(), "{gv_output:?}");
    assert_eq!(stock.repo.head().unwrap().target().unwrap(), stock_before);
    assert_eq!(gv.repo.head().unwrap().target().unwrap(), gv_before);
    assert_eq!(stock.repo.index().unwrap().write_tree().unwrap(), stock_index);
    assert_eq!(gv.repo.index().unwrap().write_tree().unwrap(), gv_index);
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

fn identity(signature: &git2::Signature<'_>) -> (Vec<u8>, Vec<u8>, i64, i32) {
    let when = signature.when();
    (
        signature.name_bytes().to_vec(),
        signature.email_bytes().to_vec(),
        when.seconds(),
        when.offset_minutes(),
    )
}

fn parents(commit: &git2::Commit<'_>) -> Vec<git2::Oid> {
    commit.parent_ids().collect()
}
