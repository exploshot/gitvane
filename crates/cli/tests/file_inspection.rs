use crate::common::{TRACKED, assert_success, json_in, repository};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const EXPECTED_HISTORY: usize = 2;
const BEYOND_ONE_REPLY_BYTES: usize = git_engine::MAX_ARCHIVE_BYTES + 1;
const SLOW_TO_COMPRESS_BYTES: usize = 128 * 1024 * 1024;
const PARTIAL_WAIT: Duration = Duration::from_secs(60);
const PARTIAL_POLL: Duration = Duration::from_millis(2);
const EXIT_HUNG_UP: i32 = 129;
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
    stopped_archive_leaves_nothing(libc::SIGINT, EXIT_INTERRUPTED);
}

#[test]
fn a_hung_up_gv_archive_leaves_no_partial_file() {
    stopped_archive_leaves_nothing(libc::SIGHUP, EXIT_HUNG_UP);
}

fn stopped_archive_leaves_nothing(signal: libc::c_int, expected_exit: i32) {
    let fixture = repository();
    let content = vec![b'a'; SLOW_TO_COMPRESS_BYTES];
    crate::common::commit_file(&fixture, "large.bin", &content);
    let folder = fixture.temp.path().join("archives");
    std::fs::create_dir(&folder).unwrap();
    let files = || std::fs::read_dir(&folder).unwrap().count();
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    unsafe {
        command.pre_exec(move || {
            libc::signal(signal, libc::SIG_DFL);
            Ok(())
        })
    };
    let mut child = command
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
    assert_eq!(unsafe { libc::kill(child.id() as i32, signal) }, 0);
    assert_eq!(child.wait().unwrap().code(), Some(expected_exit));
    assert_eq!(files(), 0);
}

#[test]
fn gv_archive_expands_export_subst_and_keeps_unknown_placeholders() {
    let fixture = repository();
    crate::common::commit_file(&fixture, ".gitattributes", "*.version export-subst\n");
    crate::common::commit_file(&fixture, "a.version", "id=$Format:%H|%an|%s|%%$ $Format:open\n");
    let crowded = format!("%(describe:{}tags)", "exclude=x,".repeat(17));
    crate::common::commit_file(&fixture, "c.version", &format!("$Format:{crowded}$\n"));
    crate::common::commit_file(
        &fixture,
        "b.version",
        "names=$Format:%D$\ndescribe=$Format:%(describe:tags=true,match=v*)$\n\
         kept=$Format:%q %(describe:contains)$\n\
         none=$Format:%(describe:match=x*)$\n\
         out=$Format:%(describe:tags,exclude=x*,exclude=v*)$\n\
         any=$Format:%(describe:tags,match=x*,match=v*)$\n",
    );
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.tag_lightweight("v1.0", head.as_object(), false).unwrap();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let output = fixture.temp.path().join("out.tar");

    let (code, reply) = json_in(
        &fixture.path,
        ["archive", "HEAD", "--format", "tar", "-o", output.to_str().unwrap()],
    );

    assert_eq!(code, 0, "{reply}");
    let written = String::from_utf8_lossy(&std::fs::read(&output).unwrap()).into_owned();
    let author = head.author().name().unwrap().to_owned();
    let subject = head.summary().unwrap().unwrap();
    for expected in [
        format!("id={}|{author}|{subject}|% $Format:open\n", head.id()),
        format!("names=HEAD -> {branch}, tag: v1.0\n"),
        format!("{crowded}\n"),
        "describe=v1.0\nkept=%q %(describe:contains)\nnone=\nout=\nany=v1.0\n".to_owned(),
    ] {
        assert!(written.contains(&expected), "{expected}: {written}");
    }
    let warning = reply.to_string();
    assert_eq!(warning.matches("b.version").count(), 1, "{warning}");
    assert!(!warning.contains("a.version"), "{warning}");
}

#[test]
fn gv_archive_stops_an_expansion_that_outgrows_the_limit() {
    let fixture = repository();
    crate::common::commit_file(&fixture, ".gitattributes", "*.version export-subst\n");
    let repeated = format!("$Format:{}$\n", "%B".repeat(git_engine::MAX_ARCHIVE_BYTES / 1024));
    test_support::write_and_stage(&fixture.repo, "a.version", &repeated);
    let head = fixture.repo.head().unwrap().target().unwrap();
    test_support::commit_staged_to(
        &fixture.repo,
        Some("HEAD"),
        &[head],
        &"m".repeat(4096),
        &crate::common::signature(),
    );
    let output = fixture.temp.path().join("out.tar");

    let (code, reply) = json_in(
        &fixture.path,
        ["archive", "HEAD", "--format", "tar", "-o", output.to_str().unwrap()],
    );

    assert_ne!(code, 0, "{reply}");
    assert!(reply["message"].as_str().unwrap().contains("size limit"), "{reply}");
    assert!(!output.exists());
}
