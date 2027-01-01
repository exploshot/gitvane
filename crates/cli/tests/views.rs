use clap::Parser;
use gitvane_cli::commands::worktree::WorktreeCommand;
use gitvane_cli::{Cli, Command, views};
use serde_json::{Value, json};
use shared_errors::ErrorClass;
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
    assert_eq!(
        views::error("refused", ErrorClass::Refused, "bad\x1b[2J\npath"),
        "error: bad\\u{1b}[2J\\npath\n"
    );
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

#[test]
fn lfs_pull_allows_one_named_host_and_prints_it_as_one_shell_word() {
    use engine_git::LfsPermission;
    use gitvane_cli::commands::lfs::LfsCommand;
    use gitvane_cli::lfs_checkout::permission_line;
    let pull = |flags: &[&str]| Cli::try_parse_from(["gv", "lfs", "pull"].iter().chain(flags));
    let accepted = [
        (vec![], [None; 4]),
        (
            vec!["--allow-server", "files.example.test"],
            [Some("files.example.test"), None, None, None],
        ),
        (vec!["--allow-private-server", "10.0.0.1"], [None, Some("10.0.0.1"), None, None]),
        (vec!["--allow-storage", "10.0.0.1:8443"], [None, None, Some("10.0.0.1:8443"), None]),
        (
            vec![
                "--allow-server",
                "https://new.example.test",
                "--instead-of",
                "https://old.example.test",
            ],
            [Some("https://new.example.test"), None, None, Some("https://old.example.test")],
        ),
    ];
    for (flags, values) in accepted {
        let [allow_server, allow_private_server, allow_storage, instead_of] =
            values.map(|value| value.map(str::to_owned));
        let command =
            LfsCommand::Pull { allow_server, allow_private_server, allow_storage, instead_of };
        assert_eq!(pull(&flags).unwrap().command, Command::Lfs { command });
    }
    for flags in [
        vec!["--yes"],
        vec!["--allow-server"],
        vec!["--allow-storage"],
        vec!["--allow-server", "a.example.test", "--allow-storage", "b.example.test"],
        vec!["--allow-server", "a.example.test", "--allow-server", "b.example.test"],
        vec!["--allow-server", "a.example.test", "--allow-private-server", "a.example.test"],
    ] {
        assert!(pull(&flags).is_err(), "{flags:?}");
    }
    let line = permission_line(&LfsPermission::Server("files.example.test:8443".to_owned()));
    assert!(line.ends_with("gv lfs pull --allow-server 'files.example.test:8443'"), "{line}");
    let line = permission_line(&LfsPermission::Storage("a'$(id)'b".to_owned()));
    assert!(line.ends_with(r"gv lfs pull --allow-storage 'a'\''$(id)'\''b'"), "{line}");
    let address = "https://files.example.test:8443/lfs".to_owned();
    for (is_inside, flag) in [(false, "server"), (true, "storage")] {
        let line =
            permission_line(&LfsPermission::Workspace { address: address.clone(), is_inside });
        let command = format!("gv lfs pull --allow-{flag} '{address}'");
        assert!(line.contains(&command), "{line}");
        assert!(line.contains("receives the files of the repository"), "{line}");
        assert_eq!(line.contains("private network"), is_inside, "{line}");
        let remembered = "https://old.example.test/lfs".to_owned();
        let once = LfsPermission::WorkspaceOnce { address: address.clone(), remembered, is_inside };
        let line = permission_line(&once);
        let command = format!("{command} --instead-of 'https://old.example.test/lfs'");
        assert!(line.ends_with(&command) && line.contains("without a sign-in"), "{line}");
        assert_eq!(line.contains("private network"), is_inside, "{line}");
    }
    let line = permission_line(&LfsPermission::ServerInside("10.0.0.1".to_owned()));
    assert!(line.ends_with("gv lfs pull --allow-private-server '10.0.0.1'"), "{line}");
}

#[test]
fn lfs_download_accepts_only_explicit_host_flags_and_has_no_yes_to_all() {
    use gitvane_cli::commands::lfs::{LfsCommand, PreviewArg};
    let cli = Cli::try_parse_from([
        "gv",
        "lfs",
        "download",
        "pointer-blob",
        "--allow-server",
        "files.example.test",
        "--allow-storage",
        "storage.example.test",
    ])
    .unwrap();
    assert_eq!(
        cli.command,
        Command::Lfs {
            command: LfsCommand::Download {
                object: "pointer-blob".to_owned(),
                remote_name: None,
                preview: PreviewArg::Image,
                allow_server: Some("files.example.test".to_owned()),
                allow_storage: Some("storage.example.test".to_owned()),
                instead_of: None,
            }
        }
    );
    assert!(Cli::try_parse_from(["gv", "lfs", "download", "pointer-blob", "--yes"]).is_err());
    assert!(
        Cli::try_parse_from(["gv", "lfs", "download", "pointer-blob", "--allow-server"]).is_err()
    );
    assert!(
        Cli::try_parse_from(["gv", "lfs", "download", "pointer-blob", "--allow-storage"]).is_err()
    );
}
