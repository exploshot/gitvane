use crate::quote::push_quoted;
use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use git_engine::GrepReport;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "grep";
const NEWLINE: char = '\n';
const SEPARATOR: char = ':';
const TRUNCATED_NOTE: &str = "results truncated at the match or scan limit";
const LINES_TRUNCATED_NOTE: &str = "long lines truncated";
const SKIPPED_NOTE: &str =
    "files skipped (binary, oversized, unavailable, changed, unsupported or non-UTF-8 path)";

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

pub async fn run(
    target: &Target,
    pattern: String,
    revision: Option<String>,
    pathspecs: Vec<String>,
) -> Result<Output, Failure> {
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
