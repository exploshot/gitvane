use crate::common;

use clap::CommandFactory;
use common::gv;
use gitvane_cli::Cli;

const MINIMUM_HELP_ENTRIES: usize = 70;
const HELP_SECTIONS: [&str; 3] = ["Arguments:", "Options:", "Commands:"];
const ENTRY_INDENTS: [usize; 2] = [2, 6];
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
    let mut paths = Vec::new();
    command_paths(&Cli::command(), Vec::new(), &mut paths);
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
        let help = String::from_utf8(output.stdout).unwrap();
        let mut in_section = false;
        for line in help.lines() {
            if HELP_SECTIONS.contains(&line) {
                in_section = true;
                continue;
            }
            if line.is_empty() {
                in_section = false;
                continue;
            }
            let indent = line.len() - line.trim_start().len();
            if !in_section || !ENTRY_INDENTS.contains(&indent) {
                continue;
            }
            population += 1;
            let entry = line.trim_start();
            let has_description = entry
                .split_once("  ")
                .is_some_and(|(_, description)| !description.trim().is_empty());
            if !has_description {
                missing.push(format!("gv {}: {entry}", path.join(" ")));
            }
        }
    }
    assert!(population >= MINIMUM_HELP_ENTRIES, "only {population} help entries were found");
    assert!(missing.is_empty(), "help entries without descriptions:\n{}", missing.join("\n"));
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
