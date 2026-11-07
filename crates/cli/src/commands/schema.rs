use crate::reply::{
    EXIT_GIT_MAINLINE_REQUIRED, EXIT_GIT_PATHSPEC_UNMATCHED, EXIT_PARTIAL_BUSY, EXIT_SUCCESS,
    Failure, INCOMPLETE_CODE, Output, SCHEMA_VERSION, exit_code,
};
use clap::CommandFactory;
use serde::Serialize;
use shared_errors::{ERROR_CODES, ErrorClass};

const COMMAND: &str = "schema";
const SUCCESS_CLASS: &str = "success";
const PARTIAL_BUSY_CLASS: &str = "partial_busy";
const GIT_PATHSPEC_UNMATCHED_CLASS: &str = "git_pathspec_unmatched";
const GIT_MAINLINE_REQUIRED_CLASS: &str = "git_mainline_required";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Schema {
    schema_version: u32,
    exit_codes: Vec<ExitCodeEntry>,
    error_codes: Vec<&'static str>,
    commands: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExitCodeEntry {
    class: &'static str,
    code: u8,
}

pub fn run() -> Result<Output, Failure> {
    let mut exit_codes = vec![ExitCodeEntry { class: SUCCESS_CLASS, code: EXIT_SUCCESS }];
    exit_codes.extend(
        ErrorClass::ALL
            .iter()
            .map(|class| ExitCodeEntry { class: class.as_str(), code: exit_code(*class) }),
    );
    exit_codes.push(ExitCodeEntry { class: PARTIAL_BUSY_CLASS, code: EXIT_PARTIAL_BUSY });
    exit_codes.push(ExitCodeEntry {
        class: GIT_PATHSPEC_UNMATCHED_CLASS,
        code: EXIT_GIT_PATHSPEC_UNMATCHED,
    });
    exit_codes.push(ExitCodeEntry {
        class: GIT_MAINLINE_REQUIRED_CLASS,
        code: EXIT_GIT_MAINLINE_REQUIRED,
    });
    let mut commands = Vec::new();
    collect_commands(&crate::Cli::command(), "", &mut commands);
    let mut error_codes = ERROR_CODES.to_vec();
    error_codes.push(INCOMPLETE_CODE);
    let schema = Schema { schema_version: SCHEMA_VERSION, exit_codes, error_codes, commands };
    let text = render(&schema);
    Output::new(COMMAND, &schema, text)
}

fn render(schema: &Schema) -> String {
    let mut output = format!("schemaVersion {}\n", schema.schema_version);
    for entry in &schema.exit_codes {
        output.push_str(&format!("exit {} {}\n", entry.code, entry.class));
    }
    for command in &schema.commands {
        output.push_str(&format!("command {command}\n"));
    }
    output
}

fn collect_commands(command: &clap::Command, prefix: &str, names: &mut Vec<String>) {
    for child in command.get_subcommands() {
        let name = if prefix.is_empty() {
            child.get_name().to_owned()
        } else {
            format!("{prefix}.{}", child.get_name())
        };
        names.push(name.clone());
        collect_commands(child, &name, names);
    }
}
