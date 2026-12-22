use clap::Parser;
use gitvane_cli::commands::worktree::WorktreeCommand;
use gitvane_cli::{Cli, Command, views};
use serde_json::{Value, json};
use shared_types::Worktree;
use std::process::Command as Process;
use unicode_width::UnicodeWidthStr;

fn row(branch: &str, path: &str) -> Value {
    json!({"branchName": branch, "path": path, "headOid": "a".repeat(40), "locked": false, "prunable": false, "isCurrent": false})
}
fn result(rows: Vec<Value>) -> Vec<Worktree> {
    serde_json::from_value(json!(rows)).unwrap()
}

#[test]
fn unicode_columns_align_and_untrusted_controls_are_escaped() {
    let mut flagged = row("界e\u{301}", "/safe/path");
    flagged["locked"] = true.into();
    flagged["prunable"] = true.into();
    let input = result(vec![flagged, row("x\n\x1b[31m\u{202e}\u{061c}", "/bad\tpath\r")]);
    let output = views::worktrees(&input);
    let lines: Vec<_> = output.lines().collect();
    assert_eq!(lines.len(), 4);
    let head_column = UnicodeWidthStr::width(&lines[1][..lines[1].find("HEAD").unwrap()]);
    for line in &lines[2..] {
        let head_at = line.find(&"a".repeat(40)).unwrap();
        assert_eq!(UnicodeWidthStr::width(&line[..head_at]), head_column);
    }
    assert!(output.contains("locked, prunable"));
    assert!(output.contains("\\n\\u{1b}[31m\\u{202e}\\u{61c}"));
    assert!(output.contains("/bad\\tpath\\r"));
    assert!(output.chars().all(|c| !c.is_control() || c == '\n'));
    assert_eq!(views::error("bad\x1b[2J\npath"), "error: bad\\u{1b}[2J\\npath\n");
}

#[test]
fn json_is_opt_in_and_piped_human_errors_use_stderr() {
    let cli = Cli::try_parse_from(["gv", "worktree", "list", "--repo", "/repo"]).unwrap();
    assert_eq!(cli.command, Command::Worktree { command: WorktreeCommand::List { status: false } });
    assert_eq!(cli.global.repo, Some("/repo".into()));
    assert!(!cli.global.json);
    let temporary = tempfile::tempdir().unwrap();
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .args(["worktree", "list", "--repo"])
        .arg(temporary.path().join("missing"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.starts_with("error: "));
    assert!(!error.contains('\x1b'));
}
