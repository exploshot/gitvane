use clap::Parser;
use gitvane_cli::Cli;
use gitvane_cli::commands::Command;
use std::process::Command as ProcessCommand;

#[test]
fn diff_layout_cli_parses_and_round_trips() {
    let get =
        Cli::try_parse_from(["gv", "settings", "get", "app.diffLayout"]).expect("get diff layout");
    assert!(matches!(get.command, Command::Settings { .. }));
    let directory = tempfile::tempdir().expect("data directory");
    let run = |args: &[&str]| {
        ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
            .args(args)
            .arg("--json")
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
            .output()
            .expect("run gv")
    };
    let initial = run(&["settings", "get", "app.diffLayout"]);
    assert!(initial.status.success());
    let initial: serde_json::Value = serde_json::from_slice(&initial.stdout).expect("initial JSON");
    assert_eq!(initial["result"], "unified");
    let set = run(&["settings", "set", "app.diffLayout", "split"]);
    assert!(set.status.success());
    let restored = run(&["settings", "get", "app.diffLayout"]);
    assert!(restored.status.success());
    let restored: serde_json::Value =
        serde_json::from_slice(&restored.stdout).expect("restored JSON");
    assert_eq!(restored["result"], "split");
    assert!(!run(&["settings", "set", "app.diffLayout", "sideways"]).status.success());
}
