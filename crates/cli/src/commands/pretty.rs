use crate::reply::{Failure, Output, expect_read};
use crate::target::Target;
use serde::Serialize;
use shared_errors::Error;
use std::io::IsTerminal;
use workspace_runtime::reads::ReadOperation;

const SEPARATOR_PREFIX: &str = "format:";
const TERMINATOR_PREFIX: &str = "tformat:";
const ONELINE_NAME: &str = "oneline";
const ONELINE_TEMPLATE: &str = "%H %s";
const MEDIUM_NAME: &str = "medium";
const PLACEHOLDER_SIGN: char = '%';
const UNKNOWN_FORMAT: &str = "unknown pretty format";
const COMMITS_PER_READ: usize = 256;

pub const FORMAT_HELP: &str =
    "Print each commit as this template: format:, tformat:, %-placeholders, oneline or medium";
pub const DATE_HELP: &str = "Date style of %ad and %cd: iso, iso-strict, short, unix or format:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pretty {
    Medium,
    Template { template: String, separated: bool },
}

#[derive(Serialize)]
pub(crate) struct Formatted {
    pub(crate) sha: String,
    pub(crate) text: String,
}

pub fn parse(value: &str) -> Result<Pretty, Error> {
    let (template, separated) = match value {
        MEDIUM_NAME => return Ok(Pretty::Medium),
        ONELINE_NAME => (ONELINE_TEMPLATE, false),
        _ => match value.strip_prefix(SEPARATOR_PREFIX) {
            Some(template) => (template, true),
            None => match value.strip_prefix(TERMINATOR_PREFIX) {
                Some(template) => (template, false),
                None if value.is_empty() || value.contains(PLACEHOLDER_SIGN) => (value, false),
                None => {
                    return Err(Error::Validation {
                        reason: format!("{UNKNOWN_FORMAT} '{value}'"),
                    });
                }
            },
        },
    };
    Ok(Pretty::Template { template: template.to_owned(), separated })
}

pub(crate) async fn render(
    target: &Target,
    command: &'static str,
    shas: &[String],
    template: &str,
    date: Option<&str>,
) -> Result<Vec<Formatted>, Failure> {
    let mut formatted = Vec::with_capacity(shas.len());
    for commits in shas.chunks(COMMITS_PER_READ) {
        let operation = ReadOperation::FormatCommits {
            commits: commits.to_vec(),
            template: template.to_owned(),
            date: date.map(str::to_owned),
        };
        let result = target.read(operation).await?;
        expect_read!(result, FormattedCommits(texts), command);
        formatted.extend(
            commits.iter().zip(texts).map(|(sha, text)| Formatted { sha: sha.clone(), text }),
        );
    }
    Ok(formatted)
}

pub(crate) fn joined(entries: &[Formatted], separated: bool) -> String {
    let mut text = String::new();
    for (index, entry) in entries.iter().enumerate() {
        if separated && index > 0 {
            text.push('\n');
        }
        text.push_str(&entry.text);
        if !separated {
            text.push('\n');
        }
    }
    text
}

pub(crate) fn exact(mut output: Output) -> Output {
    output.raw_text = !std::io::stdout().is_terminal();
    output
}
