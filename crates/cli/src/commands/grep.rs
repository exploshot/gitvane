use crate::quote::push_quoted;
use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use clap::Args;
use git_engine::GrepReport;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "grep";
const NEWLINE: char = '\n';
const SEPARATOR: char = ':';
const TRUNCATED_NOTE: &str = "results truncated at the match or scan limit";
const LINES_TRUNCATED_NOTE: &str = "long lines truncated";
const SKIPPED_NOTE: &str =
    "files skipped (binary, oversized, unavailable, changed, unsupported or non-UTF-8 path)";
const GREP_PATHSPEC_HELP: &str = "Limit the search to these pathspecs";
const GREP_PATTERN_HELP: &str = "Regular expression to search for";
const GREP_REVISION_HELP: &str = "Revision to search instead of the working tree";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct GrepArgs {
    #[arg(help = GREP_PATTERN_HELP, value_parser = crate::parse_text)]
    pub pattern: String,
    #[arg(value_name = "REV", help = GREP_REVISION_HELP, value_parser = crate::parse_text)]
    pub rev: Option<String>,
    #[arg(last = true, value_name = "PATHSPEC", help = GREP_PATHSPEC_HELP, value_parser = crate::parse_text)]
    pub pathspecs: Vec<String>,
}

fn incomplete_warning(report: &GrepReport) -> Option<String> {
    let mut notes = Vec::new();
    if report.truncated {
        notes.push(TRUNCATED_NOTE.to_owned());
    }
    if report.lines_truncated {
        notes.push(LINES_TRUNCATED_NOTE.to_owned());
    }
    if report.skipped_files > 0 {
        notes.push(format!("{} {SKIPPED_NOTE}", report.skipped_files));
    }
    (!notes.is_empty()).then(|| notes.join("; "))
}

pub async fn run(target: &Target, args: GrepArgs) -> Result<Output, Failure> {
    let GrepArgs { pattern, rev: revision, pathspecs } = args;
    let report = target
        .read(ReadOperation::GrepTree { pattern, revision, pathspecs })
        .await?
        .into_grep_tree()?;
    let mut text = String::new();
    for found in &report.matches {
        push_quoted(&mut text, &found.path, false);
        text.push_str(&format!("{SEPARATOR}{}{SEPARATOR}{}{NEWLINE}", found.line, found.text));
    }
    let warning = incomplete_warning(&report);
    Ok(Output::new(COMMAND, &OperationResult { operation: COMMAND, data: report }, text)?
        .with_warning(warning))
}
