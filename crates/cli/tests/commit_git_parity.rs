mod common;

use common::{gv_in, repository, AUTHOR, EMAIL};
use std::path::Path;
use std::process::{Command, Output};

const AMENDED_MESSAGE: &str = "corrected message";
const SECOND_FILE: &str = "second.txt";
const SECOND_CONTENT: &str = "second commit\n";
const SECOND_MESSAGE: &str = "second commit";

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
    assert_eq!(stock_after.parent_ids().collect::<Vec<_>>(), stock_before.parent_ids().collect());
    assert_eq!(gv_after.parent_ids().collect::<Vec<_>>(), gv_before.parent_ids().collect());
    assert_eq!(stock_after.parent_count(), gv_after.parent_count());
    assert_eq!(stock_after.author(), stock_before.author());
    assert_eq!(gv_after.author(), gv_before.author());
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
