use clap::Parser;
use gitvane_cli::Cli;
use gitvane_cli::commands::Command;
use std::process::Command as ProcessCommand;

#[test]
fn agent_settings_verbs_parse_at_top_level() {
    let show = Cli::try_parse_from(["gv", "settings", "show"]).expect("show settings");
    assert!(matches!(show.command, Command::Settings { .. }));
    let set = Cli::try_parse_from(["gv", "settings", "set", "agents.maxConcurrentAgents", "3"])
        .expect("set settings");
    assert!(matches!(set.command, Command::Settings { .. }));
}

#[test]
fn agent_settings_round_trip_and_reject_out_of_range() {
    let directory = tempfile::tempdir().expect("data directory");
    let run = |args: &[&str]| {
        ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
            .args(args)
            .arg("--json")
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
            .output()
            .expect("run gv")
    };
    let set = run(&["settings", "set", "agents.maxConcurrentAgents", "3"]);
    assert!(set.status.success(), "{}", String::from_utf8_lossy(&set.stderr));
    let show = run(&["settings", "show"]);
    assert!(show.status.success(), "{}", String::from_utf8_lossy(&show.stderr));
    let document: serde_json::Value = serde_json::from_slice(&show.stdout).expect("settings JSON");
    assert_eq!(document["result"]["app"]["agents"]["maxConcurrentAgents"], 3);
    let rejected = run(&["settings", "set", "sandboxing.cpuCount", "255"]);
    assert!(!rejected.status.success());
}
