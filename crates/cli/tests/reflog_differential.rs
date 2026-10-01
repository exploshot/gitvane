use crate::common;

use common::{AUTHOR, EMAIL, TRACKED, gv_in, repository};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const SECOND_CONTENT: &str = "two\n";
const SECOND_MESSAGE: &str = "second";
const AMENDED_MESSAGE: &str = "second amended";
const ROOT_MESSAGE: &str = "root amended";
const RESET_REVISION: &str = "HEAD~1";
const RESET_SUBJECT: &str = "reset: moving to HEAD~1";
const REVERT_SUBJECT: &str = "revert: Revert \"second\"";

fn git(path: &Path, args: &[&str]) -> Output {
    Command::new("git").arg("-C").arg(path).args(args).output().unwrap()
}

fn configure_identity(fixture: &common::Fixture) {
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", AUTHOR).unwrap();
    config.set_str("user.email", EMAIL).unwrap();
    config.set_bool("commit.gpgsign", false).unwrap();
}

fn add_second(fixture: &common::Fixture) {
    fs::write(fixture.path.join(TRACKED), SECOND_CONTENT).unwrap();
    let add = git(&fixture.path, &["add", TRACKED]);
    assert!(add.status.success(), "{add:?}");
    let commit = git(&fixture.path, &["commit", "-m", SECOND_MESSAGE]);
    assert!(commit.status.success(), "{commit:?}");
}

fn reflog_subject(path: &Path) -> String {
    let output = git(path, &["reflog", "show", "HEAD", "-1", "--format=%gs"]);
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim_end().to_owned()
}

fn assert_same_state(stock: &common::Fixture, gv: &common::Fixture) {
    let stock_head = stock.repo.head().unwrap().peel_to_commit().unwrap();
    let gv_head = gv.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(gv_head.tree_id(), stock_head.tree_id());
    assert_eq!(gv_head.summary().unwrap(), stock_head.summary().unwrap());
    assert_eq!(
        gv.repo.index().unwrap().write_tree().unwrap(),
        stock.repo.index().unwrap().write_tree().unwrap()
    );
    assert_eq!(
        fs::read_to_string(gv.path.join(TRACKED)).unwrap(),
        fs::read_to_string(stock.path.join(TRACKED)).unwrap()
    );
    let stock_status = git(&stock.path, &["status", "--porcelain"]);
    let gv_status = git(&gv.path, &["status", "--porcelain"]);
    assert!(stock_status.status.success());
    assert_eq!(gv_status.status.code(), stock_status.status.code());
    assert_eq!(gv_status.stdout, stock_status.stdout);
}

#[test]
fn reset_reflog_preserves_the_typed_revision() {
    let stock = repository();
    let gv = repository();
    for fixture in [&stock, &gv] {
        configure_identity(fixture);
        add_second(fixture);
    }
    let branch = gv.repo.head().unwrap().shorthand().unwrap().to_owned();
    let stock_output = git(&stock.path, &["reset", "--soft", RESET_REVISION]);
    let gv_output = gv_in(&gv.path, ["reset", &branch, RESET_REVISION, "--mode", "soft"]);
    assert_eq!(gv_output.status.code(), stock_output.status.code());
    assert_eq!(gv_output.status.code(), Some(0));
    assert_eq!(reflog_subject(&stock.path), RESET_SUBJECT);
    assert_eq!(reflog_subject(&gv.path), reflog_subject(&stock.path));
    assert_same_state(&stock, &gv);
}

fn assert_amend_reflog_matches_git(root: bool) {
    let stock = repository();
    let gv = repository();
    for fixture in [&stock, &gv] {
        configure_identity(fixture);
        if !root {
            add_second(fixture);
        }
    }
    let message = if root { ROOT_MESSAGE } else { AMENDED_MESSAGE };
    let stock_output = git(&stock.path, &["commit", "--amend", "-m", message]);
    let gv_output = gv_in(&gv.path, ["commit", "--amend", "-m", message]);
    assert_eq!(gv_output.status.code(), stock_output.status.code());
    assert_eq!(gv_output.status.code(), Some(0));
    assert_eq!(reflog_subject(&stock.path), format!("commit (amend): {message}"));
    assert_eq!(reflog_subject(&gv.path), reflog_subject(&stock.path));
    assert_same_state(&stock, &gv);
}

#[test]
fn amend_reflog_matches_git() {
    assert_amend_reflog_matches_git(false);
}

#[test]
fn root_amend_reflog_matches_git() {
    assert_amend_reflog_matches_git(true);
}

#[test]
fn revert_reflog_matches_git() {
    let stock = repository();
    let gv = repository();
    for fixture in [&stock, &gv] {
        configure_identity(fixture);
        add_second(fixture);
    }
    let stock_output = git(&stock.path, &["revert", "--no-edit", "HEAD"]);
    let gv_output = gv_in(&gv.path, ["revert", "HEAD"]);
    assert_eq!(gv_output.status.code(), stock_output.status.code());
    assert_eq!(gv_output.status.code(), Some(0));
    assert_eq!(reflog_subject(&stock.path), REVERT_SUBJECT);
    assert_eq!(reflog_subject(&gv.path), reflog_subject(&stock.path));
    assert_same_state(&stock, &gv);
}
