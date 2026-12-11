use crate::common;

use clap::CommandFactory;
use common::gv;
use gitvane_cli::Cli;

const MINIMUM_HELP_ENTRIES: usize = 70;
const START_ENTRY: &str = "[START]";

fn command_paths(command: &clap::Command, path: Vec<String>, paths: &mut Vec<Vec<String>>) {
    paths.push(path.clone());
    for subcommand in command.get_subcommands() {
        let mut child_path = path.clone();
        child_path.push(subcommand.get_name().to_owned());
        command_paths(subcommand, child_path, paths);
    }
}

#[test]
fn every_help_entry_has_a_description() {
    let command = Cli::command();
    let mut paths = Vec::new();
    command_paths(&command, Vec::new(), &mut paths);
    assert!(paths.len() >= 70, "only {} help pages were found", paths.len());

    let mut population = 0;
    let mut missing = Vec::new();
    for path in paths {
        let mut arguments = path.clone();
        arguments.push("--help".to_owned());
        let output = gv(&arguments);
        assert!(
            output.status.success(),
            "{arguments:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!output.stdout.is_empty(), "{arguments:?} printed no help");
        let page = path.iter().fold(&command, |page, name| {
            page.find_subcommand(name).expect("listed help subcommand")
        });
        for argument in page.get_arguments() {
            population += 1;
            if argument.get_help().or_else(|| argument.get_long_help()).is_none() {
                missing.push(format!("gv {}: {}", path.join(" "), argument.get_id()));
            }
        }
        for child in page.get_subcommands() {
            population += 1;
            if child.get_about().or_else(|| child.get_long_about()).is_none() {
                missing.push(format!("gv {}: {}", path.join(" "), child.get_name()));
            }
        }
    }
    assert!(population >= MINIMUM_HELP_ENTRIES, "only {population} help entries were found");
    assert!(missing.is_empty(), "help entries without descriptions:\n{}", missing.join("\n"));
}

#[test]
fn jira_read_help_describes_routes_and_arguments() {
    let command = Cli::command();
    let issue = command.find_subcommand("issue").expect("issue command");
    let jira = issue.find_subcommand("jira").expect("Jira command");
    for (name, argument) in [("list", "project_key"), ("show", "issue_id"), ("search", "jql")] {
        let route = jira.find_subcommand(name).expect("Jira read command");
        assert!(route.get_about().is_some(), "{name} has no description");
        assert!(
            route
                .get_arguments()
                .any(|entry| { entry.get_id().as_str() == argument && entry.get_help().is_some() }),
            "{name} has no {argument} description"
        );
    }
}

#[test]
fn worktree_add_start_help_describes_both_branch_modes() {
    let arguments = ["worktree", "add", "--help"];
    let output = gv(arguments);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let help = String::from_utf8(output.stdout).unwrap();
    let start_entries: Vec<_> =
        help.lines().filter(|line| line.trim_start().starts_with(START_ENTRY)).collect();
    assert_eq!(start_entries.len(), 1, "expected one {START_ENTRY} entry in:\n{help}");
    let description = start_entries[0].trim_start();
    assert!(description.contains("without -b"), "{description}");
    assert!(description.contains("with -b"), "{description}");
}

#[test]
fn push_help_describes_revision_refspecs() {
    let output = gv(["push", "--help"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("SOURCE[:DESTINATION]"), "{help}");
    assert!(help.contains("Local branch/revision"), "{help}");
}
