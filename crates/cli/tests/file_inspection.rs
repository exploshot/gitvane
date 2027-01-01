use crate::common::{TRACKED, assert_success, json_in, repository};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const EXPECTED_HISTORY: usize = 2;
const BEYOND_ONE_REPLY_BYTES: usize = git_engine::MAX_ARCHIVE_BYTES + 1;
const SLOW_TO_COMPRESS_BYTES: usize = 128 * 1024 * 1024;
const PARTIAL_WAIT: Duration = Duration::from_secs(60);
const PARTIAL_POLL: Duration = Duration::from_millis(2);
const EXIT_INTERRUPTED: i32 = 130;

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

#[test]
fn an_interrupted_gv_archive_leaves_no_partial_file() {
    let fixture = repository();
    let content = vec![b'a'; SLOW_TO_COMPRESS_BYTES];
    crate::common::commit_file(&fixture, "large.bin", &content);
    let folder = fixture.temp.path().join("archives");
    std::fs::create_dir(&folder).unwrap();
    let files = || std::fs::read_dir(&folder).unwrap().count();
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .args(["archive", "HEAD", "--format", "tar.gz", "-o"])
        .arg(folder.join("out.tar.gz"))
        .env("GITVANE_DATA_DIR", fixture.temp.path().join("app-data"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while files() == 0 && start.elapsed() < PARTIAL_WAIT {
        assert!(child.try_wait().unwrap().is_none());
        std::thread::sleep(PARTIAL_POLL);
    }
    assert_eq!(files(), 1);
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    assert_eq!(child.wait().unwrap().code(), Some(EXIT_INTERRUPTED));
    assert_eq!(files(), 0);
}

#[test]
fn gv_archive_expands_export_subst_and_refuses_what_it_cannot_expand() {
    let fixture = repository();
    crate::common::commit_file(&fixture, ".gitattributes", "*.version export-subst\n");
    crate::common::commit_file(&fixture, "a.version", "id=$Format:%H|%an|%s|%%$ $Format:open\n");
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let output = fixture.temp.path().join("out.tar");
    let archive = ["archive", "HEAD", "--format", "tar", "-o", output.to_str().unwrap()];

    let (code, reply) = json_in(&fixture.path, archive);

    assert_eq!(code, 0, "{reply}");
    let written = String::from_utf8_lossy(&std::fs::read(&output).unwrap()).into_owned();
    let expected = format!(
        "id={}|{}|{}|% $Format:open\n",
        head.id(),
        head.author().name().unwrap(),
        head.summary().unwrap().unwrap(),
    );
    assert!(written.contains(&expected), "{written}");

    crate::common::commit_file(&fixture, "b.version", "$Format:%d$\n");
    let (code, reply) = json_in(&fixture.path, archive);

    assert_ne!(code, 0, "{reply}");
    assert!(reply["message"].as_str().unwrap().contains("%d"), "{reply}");
}
