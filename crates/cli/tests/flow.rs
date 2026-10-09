use clap::Parser;
use gitvane_cli::Cli;
use gitvane_cli::commands::{Command, flow::FlowCommand};
use std::process::Command as ProcessCommand;

#[test]
fn flow_subcommands_parse_without_a_repository() {
    let cases: [&[&str]; 6] = [
        &["gv", "flow", "list"],
        &["gv", "flow", "show", "flow-example"],
        &["gv", "flow", "validate", "flow.yaml"],
        &["gv", "flow", "simulate", "flow-example"],
        &["gv", "flow", "import", "flow.yaml"],
        &["gv", "flow", "export", "flow-example"],
    ];
    assert_eq!(cases.len(), 6);
    for case in cases {
        let cli = Cli::try_parse_from(case.iter().copied()).expect("flow command");
        assert!(matches!(cli.command, Command::Flow { .. }));
    }
}

#[test]
fn flow_simulation_choices_and_version_parse() {
    let simulation = Cli::try_parse_from([
        "gv",
        "flow",
        "simulate",
        "flow-example",
        "--choice",
        "worker=failed",
    ])
    .expect("simulate command");
    assert!(matches!(simulation.command, Command::Flow {
        command: FlowCommand::Simulate { choices, .. }
    } if choices == ["worker=failed"]));
    let export = Cli::try_parse_from(["gv", "flow", "export", "flow-example", "--version", "2"])
        .expect("export command");
    assert!(matches!(
        export.command,
        Command::Flow { command: FlowCommand::Export { version: Some(2), .. } }
    ));
}

#[tokio::test]
async fn flow_validation_runs_without_opening_a_repository() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("flow.yaml");
    let yaml =
        workspace_runtime::flows::export_yaml(&workspace_runtime::flows::built_in_definition())
            .expect("built-in YAML");
    std::fs::write(&path, yaml).expect("write YAML");
    let result = gitvane_cli::commands::flow::run(FlowCommand::Validate { path }).await;
    assert!(result.is_ok());
}

#[test]
fn gv_flow_library_commands_work_without_a_repository() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let yaml_path = directory.path().join("import.yaml");
    let yaml =
        workspace_runtime::flows::export_yaml(&workspace_runtime::flows::built_in_definition())
            .expect("built-in YAML")
            .replace(workspace_runtime::flows::BUILTIN_FLOW_ID, "imported-flow");
    std::fs::write(&yaml_path, yaml).expect("write import YAML");
    let yaml_path = yaml_path.to_str().expect("YAML path");

    for arguments in [
        vec!["flow", "validate", yaml_path],
        vec!["flow", "import", yaml_path],
        vec!["flow", "list"],
        vec!["flow", "show", "imported-flow"],
        vec!["flow", "simulate", "imported-flow"],
        vec!["flow", "export", "imported-flow"],
    ] {
        let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
            .args(&arguments)
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
            .output()
            .expect("run gv flow");
        assert!(
            output.status.success(),
            "{}: {}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!output.stdout.is_empty(), "{}", arguments.join(" "));
    }

    let duplicate_choice = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "flow",
            "simulate",
            "imported-flow",
            "--choice",
            "implement=failed",
            "--choice",
            "implement=completed",
            "--json",
        ])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("run gv flow with duplicate choice");
    assert!(!duplicate_choice.status.success());
    let response: serde_json::Value =
        serde_json::from_slice(&duplicate_choice.stdout).expect("flow failure JSON");
    assert_eq!(response["code"], "flow_simulation_choice");
}

#[tokio::test]
async fn flow_show_renders_a_saved_unwired_gui_draft() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let sql = store::open_app_sql_store(directory.path()).expect("open flow store");
    workspace_runtime::flows::ensure_builtin(&sql).await.expect("built-in flow");
    let mut draft = workspace_runtime::flows::built_in_definition();
    let edge_count = draft.edges.len();
    assert!(edge_count > 0);
    let expected_edges = edge_count - 1;
    draft.edges.pop().expect("built-in connection");
    assert!(workspace_runtime::flows::validate(&draft).is_err());
    sql.save_flow_draft(draft.clone()).await.expect("save GUI draft");
    drop(sql);

    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .args(["flow", "show", &draft.id])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .expect("show saved draft");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let yaml = String::from_utf8(output.stdout).expect("flow YAML");
    assert!(yaml.contains(&draft.id));
    assert_eq!(yaml.matches("outcome:").count(), expected_edges);
}
