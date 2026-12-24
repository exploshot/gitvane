use crate::common::{TRACKED, assert_success, json_in, repository};

const EXPECTED_HISTORY: usize = 2;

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
