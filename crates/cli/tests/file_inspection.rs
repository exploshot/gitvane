use crate::common::{TRACKED, assert_success, json_in, repository};

const EXPECTED_HISTORY: usize = 2;
const BEYOND_ONE_REPLY_BYTES: usize = git_engine::MAX_ARCHIVE_BYTES + 1;

#[test]
fn gv_log_follow_and_path_alias_emit_file_history_json() {
    let fixture = repository();
    test_support::write_and_stage(&fixture.repo, TRACKED, "two\n");
    let changed = test_support::commit_staged_to(
        &fixture.repo,
        Some("HEAD"),
        &[fixture.head],
        "changed",
        &crate::common::signature(),
    );
    for flag in ["--follow", "--path"] {
        let (code, reply) = json_in(&fixture.path, ["log", flag, TRACKED]);
        assert_eq!(code, 0, "{flag}: {reply}");
        assert_success(&reply, "log", "fileHistory");
        let entries = reply["result"]["data"].as_array().unwrap();
        assert_eq!(entries.len(), EXPECTED_HISTORY);
        assert_eq!(entries[0]["sha"], changed.to_string());
    }
    let nested = fixture.path.join("nested");
    std::fs::create_dir(&nested).unwrap();
    let (code, reply) = json_in(&nested, ["log", "--follow", "../tracked.txt"]);
    assert_eq!(code, 0);
    assert_success(&reply, "log", "fileHistory");
    assert_eq!(reply["result"]["data"][0]["path"], TRACKED);
}

#[test]
fn gv_blame_revision_emits_line_commit_and_subject_json() {
    let fixture = repository();
    let (code, reply) =
        json_in(&fixture.path, ["blame", TRACKED, "--rev", &fixture.head.to_string()]);
    assert_eq!(code, 0);
    assert_success(&reply, "blame", "fileBlame");
    assert_eq!(reply["result"]["data"]["lines"][0]["sha"], fixture.head.to_string());
    assert_eq!(reply["result"]["data"]["lines"][0]["summary"], "fixture");
}

#[test]
fn gv_archive_writes_a_file_larger_than_one_reply() {
    let fixture = repository();
    let content = vec![b'a'; BEYOND_ONE_REPLY_BYTES];
    crate::common::commit_file(&fixture, "large.bin", &content);
    let output = fixture.temp.path().join("out.tar");
    let output_text = output.to_str().unwrap();

    let (code, reply) =
        json_in(&fixture.path, ["archive", "HEAD", "--format", "tar", "-o", output_text]);

    assert_eq!(code, 0, "{reply}");
    let written = std::fs::metadata(&output).unwrap().len();
    assert!(written > BEYOND_ONE_REPLY_BYTES as u64);
    assert_eq!(reply["result"]["data"]["bytes"], written);
}

#[test]
fn gv_archive_leaves_out_what_the_tree_marks_export_ignore() {
    let fixture = repository();
    crate::common::commit_file(
        &fixture,
        ".gitattributes",
        "*.secret export-ignore\ndocs/ export-ignore\n",
    );
    for name in ["a.secret", "docs/page.txt", "kept.txt"] {
        crate::common::commit_file(&fixture, name, "body\n");
    }
    let output = fixture.temp.path().join("out.tar");

    let (code, reply) = json_in(
        &fixture.path,
        ["archive", "HEAD", "--format", "tar", "-o", output.to_str().unwrap()],
    );

    assert_eq!(code, 0, "{reply}");
    let written = String::from_utf8_lossy(&std::fs::read(&output).unwrap()).into_owned();
    assert!(written.contains("kept.txt"));
    assert!(!written.contains("a.secret"));
    assert!(!written.contains("docs/page.txt"));
}
