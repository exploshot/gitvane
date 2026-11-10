use crate::common;

use common::{assert_failure, assert_success, json_in};

const HEAD_REF: &str = "HEAD";

const BACKUP_REF: &str = "refs/backup/before-rewrite";
const BACKUP_GLOB: &str = "refs/backup/*";
const BRANCH_REF: &str = "refs/heads/written";
const ALLOW_PROTECTED: &str = "--allow-protected";
const OLD_FLAG: &str = "--old";
const EXIT_REFUSED: i32 = 4;
const EXIT_CONFLICT: i32 = 5;

fn backup_ref_count(fixture: &common::Fixture) -> usize {
    fixture.repo.references_glob(BACKUP_GLOB).unwrap().count()
}

fn second_commit(fixture: &common::Fixture) -> git2::Oid {
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    fixture
        .repo
        .commit(None, &signature, &signature, "second", &parent.tree().unwrap(), &[&parent])
        .unwrap()
}

#[test]
fn ref_set_creates_a_ref_outside_heads_and_tags() {
    let fixture = common::repository();
    assert_eq!(backup_ref_count(&fixture), 0);
    let (exit, reply) = json_in(&fixture.path, ["ref", "set", BACKUP_REF, "HEAD"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "ref.set", "setRef");
    assert_eq!(reply["result"]["data"]["newOid"], fixture.head.to_string());
    assert!(reply["result"]["data"]["oldOid"].is_null());
    assert_eq!(backup_ref_count(&fixture), 1);
    assert_eq!(fixture.repo.refname_to_id(BACKUP_REF).unwrap(), fixture.head);
}

#[test]
fn ref_set_updates_when_the_expected_old_value_matches() {
    let fixture = common::repository();
    let next = second_commit(&fixture);
    fixture.repo.reference(BACKUP_REF, fixture.head, false, "seed").unwrap();
    let head = fixture.head.to_string();
    let (exit, reply) = json_in(
        &fixture.path,
        ["ref", "set", BACKUP_REF, &next.to_string(), OLD_FLAG, head.as_str()],
    );
    assert_eq!(exit, 0);
    assert_success(&reply, "ref.set", "setRef");
    assert_eq!(reply["result"]["data"]["oldOid"], head);
    assert_eq!(fixture.repo.refname_to_id(BACKUP_REF).unwrap(), next);
}

#[test]
fn ref_set_refuses_a_wrong_old_value_and_leaves_the_ref() {
    let fixture = common::repository();
    let next = second_commit(&fixture);
    fixture.repo.reference(BACKUP_REF, fixture.head, false, "seed").unwrap();
    let wrong = next.to_string();
    let (exit, reply) =
        json_in(&fixture.path, ["ref", "set", BACKUP_REF, "HEAD", OLD_FLAG, wrong.as_str()]);
    assert_eq!(exit, EXIT_CONFLICT);
    assert_failure(&reply, "ref_old_value_mismatch", "conflict");
    assert_eq!(fixture.repo.refname_to_id(BACKUP_REF).unwrap(), fixture.head);
    assert_eq!(backup_ref_count(&fixture), 1);
}

#[test]
fn ref_set_refuses_branch_namespace_without_the_flag() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["ref", "set", BRANCH_REF, "HEAD"]);
    assert_eq!(exit, EXIT_REFUSED);
    assert_failure(&reply, "ref_write_protected", "refused");
    assert!(fixture.repo.find_reference(BRANCH_REF).is_err());
    let (exit, reply) = json_in(&fixture.path, ["ref", "set", BRANCH_REF, "HEAD", ALLOW_PROTECTED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "ref.set", "setRef");
    assert_eq!(fixture.repo.refname_to_id(BRANCH_REF).unwrap(), fixture.head);
}

#[test]
fn ref_delete_removes_the_ref_and_refuses_a_wrong_old_value() {
    let fixture = common::repository();
    let next = second_commit(&fixture);
    fixture.repo.reference(BACKUP_REF, fixture.head, false, "seed").unwrap();
    assert_eq!(backup_ref_count(&fixture), 1);
    let wrong = next.to_string();
    let (exit, reply) =
        json_in(&fixture.path, ["ref", "delete", BACKUP_REF, OLD_FLAG, wrong.as_str()]);
    assert_eq!(exit, EXIT_CONFLICT);
    assert_failure(&reply, "ref_old_value_mismatch", "conflict");
    assert_eq!(backup_ref_count(&fixture), 1);
    let head = fixture.head.to_string();
    let (exit, reply) =
        json_in(&fixture.path, ["ref", "delete", BACKUP_REF, OLD_FLAG, head.as_str()]);
    assert_eq!(exit, 0);
    assert_success(&reply, "ref.delete", "deleteRef");
    assert_eq!(backup_ref_count(&fixture), 0);
}

#[test]
fn ref_delete_refuses_head_even_with_the_flag() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["ref", "delete", HEAD_REF, ALLOW_PROTECTED]);
    assert_eq!(exit, EXIT_REFUSED);
    assert_failure(&reply, "ref_write_protected", "refused");
    assert!(fixture.repo.head().is_ok());
}

#[test]
fn ref_set_and_delete_refuse_a_branch_checked_out_in_a_worktree() {
    let fixture = common::repository();
    let checked_out = fixture.repo.head().unwrap().name().unwrap().to_owned();
    let before = fixture.repo.refname_to_id(&checked_out).unwrap();
    let next = second_commit(&fixture).to_string();
    let (exit, reply) =
        json_in(&fixture.path, ["ref", "set", &checked_out, &next, ALLOW_PROTECTED]);
    assert_eq!(exit, EXIT_REFUSED);
    assert_failure(&reply, "worktree_branch_checked_out", "refused");
    let (exit, reply) = json_in(&fixture.path, ["ref", "delete", &checked_out, ALLOW_PROTECTED]);
    assert_eq!(exit, EXIT_REFUSED);
    assert_failure(&reply, "worktree_branch_checked_out", "refused");
    assert_eq!(fixture.repo.refname_to_id(&checked_out).unwrap(), before);
}
