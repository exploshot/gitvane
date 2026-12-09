use crate::common;

use common::{TRACKED, assert_failure, assert_success, commit_file, gv_in, json_in};
use gitvane_cli::{Failure, GlobalArgs, Target, commands::show};
use shared_errors::Error;
use std::os::unix::fs::symlink;

#[test]
fn show_resolves_short_id_and_parent_expression() {
    let fixture = common::repository();
    commit_file(&fixture, TRACKED, "second\n");
    let short = &fixture.head.to_string()[..8];
    for revision in [short, "HEAD~1"] {
        let (exit, reply) = json_in(&fixture.path, ["show", revision]);
        assert_eq!(exit, 0);
        assert_success(&reply, "show", "show");
        assert_eq!(reply["result"]["data"]["commit"]["sha"], fixture.head.to_string());
        let files = reply["result"]["data"]["files"].as_array().unwrap();
        assert_eq!(
            files.len(),
            fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap().len()
        );
        assert!(!files.is_empty());
        assert_eq!(files[0]["newPath"], TRACKED);
    }
    let human = gv_in(&fixture.path, ["show", short]);
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("commit "));
    assert!(text.contains(TRACKED));
}

#[test]
fn show_reads_text_blob_at_revision_and_reports_missing_path() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["show", &format!("{}:{TRACKED}", fixture.head)]);
    assert_eq!(exit, 0);
    assert_success(&reply, "show", "show");
    assert_eq!(reply["result"]["data"]["content"], "one\n");
    assert_eq!(reply["result"]["data"]["path"], TRACKED);

    let (exit, reply) = json_in(&fixture.path, ["show", &format!("{}:missing.txt", fixture.head)]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "revision_file_not_found", "not_found");
}

#[test]
fn show_reads_revision_tree_when_checkout_path_is_a_symlink() {
    let fixture = common::repository();
    std::fs::remove_file(fixture.path.join(TRACKED)).unwrap();
    let outside = fixture.temp.path().join("outside.txt");
    std::fs::write(&outside, "outside\n").unwrap();
    symlink(&outside, fixture.path.join(TRACKED)).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["show", &format!("{}:{TRACKED}", fixture.head)]);
    assert_eq!(exit, 0);
    assert_success(&reply, "show", "show");
    assert_eq!(reply["result"]["data"]["content"], "one\n");
    assert_eq!(reply["result"]["data"]["path"], TRACKED);
}

#[test]
fn show_rejects_absolute_and_parent_revision_paths() {
    let fixture = common::repository();
    for path in ["/tmp/outside.txt", "../tracked.txt", "folder/../tracked.txt"] {
        let (exit, reply) = json_in(&fixture.path, ["show", &format!("{}:{path}", fixture.head)]);
        assert_eq!(exit, 2, "{path:?}: {reply}");
        assert_failure(&reply, "validation", "invalid_input");
    }
}

#[tokio::test]
async fn show_rejects_nul_revision_path_before_reading() {
    let fixture = common::repository();
    let global = GlobalArgs { repo: Some(fixture.path.clone()), ..GlobalArgs::default() };
    let target = Target::open(&global).await.unwrap();
    let result = show::run(&target, &format!("{}:bad\0path", fixture.head), false, false).await;
    assert!(matches!(result, Err(Failure::Local(Error::Validation { .. }))));
    target.close().await.unwrap();
}

#[test]
fn show_refuses_binary_blob_at_revision() {
    let fixture = common::repository();
    commit_file(&fixture, "binary.bin", [0u8, 1, 2]);
    let revision = fixture.repo.head().unwrap().target().unwrap();

    let (exit, reply) = json_in(&fixture.path, ["show", &format!("{revision}:binary.bin")]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "file_inspection_refused", "refused");
}

#[test]
fn show_stat_lists_the_changed_files_of_the_commit() {
    let fixture = common::repository();
    commit_file(&fixture, TRACKED, "second\n");
    commit_file(&fixture, "other.txt", "other\n");
    let (exit, reply) = json_in(&fixture.path, ["show", "--stat", "HEAD"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "show", "show");
    let stats = reply["result"]["data"]["stats"].as_array().unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0]["path"], "other.txt");
    let human = gv_in(&fixture.path, ["show", "--stat", "HEAD"]);
    assert!(human.status.success());
    assert!(String::from_utf8(human.stdout).unwrap().contains("other.txt"));
}
