use crate::common::{self, json_data};

#[test]
fn notes_are_written_only_from_a_terminal() {
    let fixture = common::repository();
    let data = tempfile::tempdir().expect("data");
    let commands: [&[&str]; 3] = [
        &["code-note", "add", common::TRACKED, "text"],
        &["code-note", "edit", "note", "text"],
        &["code-note", "remove", "note"],
    ];
    for command in commands {
        let (code, reply) = json_data(data.path(), &fixture.path, command);
        assert_eq!(code, i32::from(gitvane_cli::reply::EXIT_INVALID_INPUT), "{reply}");
        assert_eq!(reply["code"], "validation", "{reply}");
        assert!(reply["message"].as_str().expect("message").contains("terminal"), "{reply}");
    }
}

#[test]
fn an_agent_run_cannot_be_named_from_outside() {
    let fixture = common::repository();
    let output = common::gv_in_isolated(
        &fixture.path,
        ["code-note", "add", common::TRACKED, "text", "--agent-run", "codex"],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--agent-run"));
}
