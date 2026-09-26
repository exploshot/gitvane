use crate::common;

use common::{assert_success, gv_in, json_in, repository};
use serde_json::Value;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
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

#[test]
fn local_review_text_escapes_stored_terminal_controls() {
    let fixture = repository();
    std::fs::write(fixture.path.join(common::TRACKED), "two\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "change", &tree, &[&parent]).unwrap();
    let title = "Review \u{202e}hidden\u{2069}";
    let escaped_title = "Review \\u{202e}hidden\\u{2069}";
    let created = gv_in(
        &fixture.path,
        ["review", "create", "topic", "--title", title, "--base", "HEAD^", "--head", "HEAD"],
    );
    assert!(created.status.success(), "{}", String::from_utf8_lossy(&created.stderr));
    let created_text = String::from_utf8(created.stdout).unwrap();
    assert!(!created_text.contains('\u{202e}'));
    let (code, created_json) = review(&fixture.path, &["show", "topic"]);
    assert_eq!(code, 0, "{created_json}");
    assert_eq!(created_json["result"]["data"]["title"], title);
    let revision = created_json["result"]["data"]["revisionOid"].as_str().unwrap();
    for args in [vec!["review", "list"], vec!["review", "show", "topic"]] {
        let output = gv_in(&fixture.path, args);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains(escaped_title), "{text}");
        assert!(!text.contains('\u{202e}'));
        assert!(!text.contains('\u{2069}'));
    }
    let body = "check\u{001b}[31m\nnext";
    let args = [
        "review",
        "comment",
        "topic",
        "--revision",
        revision,
        "--thread",
        "thread-one",
        "--comment-id",
        "comment-one",
        "--file",
        common::TRACKED,
        "--line",
        "1",
        "--body",
        body,
    ];
    let commented = gv_in(&fixture.path, args);
    assert!(commented.status.success(), "{}", String::from_utf8_lossy(&commented.stderr));
    let commented_text = String::from_utf8(commented.stdout).unwrap();
    assert!(commented_text.contains(escaped_title), "{commented_text}");
    assert!(commented_text.contains("check\\u{1b}[31m\\nnext"), "{commented_text}");
    assert!(!commented_text.contains('\u{001b}'));
    assert!(!commented_text.contains('\u{202e}'));
    let shown = gv_in(&fixture.path, ["review", "show", "topic"]);
    assert!(shown.status.success(), "{}", String::from_utf8_lossy(&shown.stderr));
    let shown_text = String::from_utf8(shown.stdout).unwrap();
    assert!(shown_text.contains(escaped_title), "{shown_text}");
    assert!(shown_text.contains("check\\u{1b}[31m\\nnext"), "{shown_text}");
    assert!(!shown_text.contains('\u{001b}'));
    let (code, json) = review(&fixture.path, &["show", "topic"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["result"]["data"]["threads"][0]["comments"][0]["body"], body);
}

#[test]
fn local_review_rejects_ansi_control_in_title() {
    let fixture = repository();
    let head = fixture.head.to_string();
    let (code, rejected) = review(
        &fixture.path,
        &[
            "create",
            "topic",
            "--title",
            "Review \u{202e}\u{001b}[31mhidden",
            "--base",
            &head,
            "--head",
            &head,
        ],
    );
    assert_ne!(code, 0, "{rejected}");
    assert!(fixture.repo.find_reference("refs/local-prs/topic").is_err());
}

#[cfg(unix)]
#[test]
fn local_review_create_obeys_configured_reference_transaction_hook() {
    let fixture = repository();
    let hooks = fixture.path.join("configured-hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("reference-transaction");
    std::fs::write(&hook, "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$(dirname \"$0\")/trace\"\nif [ \"$1\" = prepared ]; then exit 1; fi\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    fixture.repo.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    let head = fixture.head.to_string();
    let (code, result) = review(
        &fixture.path,
        &["create", "topic", "--title", "Review", "--base", &head, "--head", &head],
    );
    assert_ne!(code, 0, "{result}");
    assert_eq!(std::fs::read_to_string(hooks.join("trace")).unwrap(), "prepared\naborted\n");
    assert!(fixture.repo.find_reference("refs/local-prs/topic").is_err());
}

#[cfg(unix)]
#[test]
fn local_review_comment_obeys_configured_reference_transaction_hook() {
    let fixture = repository();
    std::fs::write(fixture.path.join(common::TRACKED), "two\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "change", &tree, &[&parent]).unwrap();
    let (code, created) = review(
        &fixture.path,
        &["create", "topic", "--title", "Review", "--base", "HEAD^", "--head", "HEAD"],
    );
    assert_eq!(code, 0, "{created}");
    let revision = created["result"]["data"]["revisionOid"].as_str().unwrap();
    let hooks = fixture.path.join("configured-hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("reference-transaction");
    std::fs::write(&hook, "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$(dirname \"$0\")/trace\"\nif [ \"$1\" = prepared ]; then exit 1; fi\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    fixture.repo.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
    let (code, result) = review(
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
            common::TRACKED,
            "--line",
            "1",
            "--body",
            "Blocked",
        ],
    );
    assert_ne!(code, 0, "{result}");
    assert_eq!(std::fs::read_to_string(hooks.join("trace")).unwrap(), "prepared\naborted\n");
    assert_eq!(fixture.repo.refname_to_id("refs/local-prs/topic").unwrap().to_string(), revision);
}
