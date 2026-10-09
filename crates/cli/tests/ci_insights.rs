use clap::{CommandFactory, Parser};
use gitvane_cli::commands::{Command, insights::InsightsCommand};
use gitvane_cli::{Cli, GlobalArgs};

#[test]
fn ci_insights_json_command_parses() {
    let cli = Cli::try_parse_from(["gv", "insights", "ci", "--json"]).expect("parse");
    assert!(cli.global.json);
    assert_eq!(cli.command, Command::Insights { command: InsightsCommand::Ci { number: None } });
    let root = Cli::command();
    let insights = root.find_subcommand("insights").expect("insights");
    let ci = insights.find_subcommand("ci").expect("CI command");
    assert_eq!(ci.get_name(), "ci");
    assert!(ci.get_about().is_some());
}

#[tokio::test]
async fn absent_repository_returns_typed_unavailable_result() {
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("absent");
    let global = GlobalArgs { repo: Some(missing), json: true, ..GlobalArgs::default() };
    let output = gitvane_cli::commands::run(
        Command::Insights { command: InsightsCommand::Ci { number: None } },
        &global,
    )
    .await
    .expect("unavailable output");
    assert_eq!(output.command, "insights.ci");
    assert_eq!(output.result["kind"], "unavailable");
    assert_eq!(output.result["data"]["reason"], "repositoryUnavailable");
}
