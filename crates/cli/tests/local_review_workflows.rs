mod common;

use common::{assert_success, json_in, repository};
use serde_json::Value;
use std::path::Path;

fn review(repo: &Path, args: &[&str]) -> (i32, Value) {
    let mut command = vec!["review"];
    command.extend_from_slice(args);
    json_in(repo, command)
}

#[test]
fn local_review_create_list_show_and_comment_are_isolated() {
    let fixture = repository();
    std::fs::write(fixture.path.join(common::TRACKED), "two\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let head = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "change", &tree, &[&parent])
        .unwrap()
        .to_string();
    let (code, created) = review(
        &fixture.path,
        &["create", "topic", "--title", "A local change", "--base", "HEAD^", "--head", "HEAD"],
    );
    assert_eq!(code, 0, "{created}");
    assert_success(&created, "review.create", "create");
    assert_eq!(created["result"]["data"]["baseOid"], fixture.head.to_string());
    assert_eq!(created["result"]["data"]["headOid"], head);
    let revision = created["result"]["data"]["revisionOid"].as_str().unwrap();
    let (code, listed) = review(&fixture.path, &["list"]);
    assert_eq!(code, 0, "{listed}");
    assert_success(&listed, "review.list", "list");
    assert_eq!(listed["result"]["data"].as_array().unwrap().len(), 1);
    let (code, shown) = review(&fixture.path, &["show", "topic"]);
    assert_eq!(code, 0, "{shown}");
    assert_success(&shown, "review.show", "show");
    assert_eq!(shown["result"]["data"]["id"], "topic");
    assert!(shown["result"]["data"]["threads"].as_array().unwrap().is_empty());
    let (code, commented) = review(
        &fixture.path,
        &[
            "comment",
            "topic",
            "--revision",
            revision,
            "--thread",
            "thread-one",
            "--comment-id",
            "comment-one",
            "--file",
            "tracked.txt",
            "--line",
            "1",
            "--body",
            "Please check",
        ],
    );
    assert_eq!(code, 0, "{commented}");
    assert_success(&commented, "review.comment", "comment");
    let (code, shown_again) = review(&fixture.path, &["show", "topic"]);
    assert_eq!(code, 0, "{shown_again}");
    let threads = shown_again["result"]["data"]["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0]["comments"][0]["body"], "Please check");
    let new_revision = shown_again["result"]["data"]["revisionOid"].as_str().unwrap();
    let (code, replied) = review(
        &fixture.path,
        &[
            "comment",
            "topic",
            "--revision",
            new_revision,
            "--thread",
            "thread-one",
            "--comment-id",
            "comment-two",
            "--body",
            "Agreed",
        ],
    );
    assert_eq!(code, 0, "{replied}");
    assert_eq!(replied["result"]["data"]["threads"][0]["comments"][1]["body"], "Agreed");
    let (code, stale) = review(
        &fixture.path,
        &[
            "comment",
            "topic",
            "--revision",
            revision,
            "--thread",
            "thread-one",
            "--comment-id",
            "comment-three",
            "--body",
            "Stale",
        ],
    );
    assert_ne!(code, 0, "{stale}");
}

#[test]
fn local_review_missing_and_duplicate_are_reported() {
    let fixture = repository();
    let (code, missing) = review(&fixture.path, &["show", "absent"]);
    assert_eq!(code, 3, "{missing}");
    let head = fixture.head.to_string();
    let args = ["create", "topic", "--title", "A local change", "--base", &head, "--head", &head];
    let (code, _) = review(&fixture.path, &args);
    assert_eq!(code, 0);
    let (code, duplicate) = review(&fixture.path, &args);
    assert_ne!(code, 0, "{duplicate}");
}
