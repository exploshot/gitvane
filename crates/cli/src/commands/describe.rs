use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use clap::Args;
use engine_git::{DEFAULT_DIRTY_MARK, DESCRIBE_OPERATION, DescribeOutcome, DescribeSpec};
use shared_errors::Error;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = DESCRIBE_OPERATION;
const REFUSAL_EXIT: u8 = 128;
const DEFAULT_BROKEN_MARK: &str = "-broken";
const REVISION_HELP: &str = "Revisions to name, one line each; HEAD when left out";
const ALL_HELP: &str = "Use every ref, not only tags";
const CONTAINS_HELP: &str = "Name each commit after a tag that contains it";
const CANDIDATES_HELP: &str = "Compare at most N tags; 0 accepts only a tag on the commit itself";
const BROKEN_HELP: &str = "Append a mark when the changes cannot be read";
const TAGS_HELP: &str = "Use lightweight tags too";
const ALWAYS_HELP: &str = "Print the abbreviated commit ID when no tag fits";
const LONG_HELP: &str = "Always print tag, distance and commit ID";
const ABBREV_HELP: &str = "Show at least N digits of the commit ID; 0 prints only the tag";
const EXACT_MATCH_HELP: &str = "Accept only a tag on the commit itself";
const MATCH_HELP: &str = "Use only tags whose name matches the glob; repeatable";
const EXCLUDE_HELP: &str = "Skip tags whose name matches the glob; repeatable";
const DIRTY_HELP: &str = "Append a mark when tracked files are changed";
const FIRST_PARENT_HELP: &str = "Follow only the first parent of merge commits";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct DescribeArgs {
    #[arg(value_name = "REVISION", help = REVISION_HELP, value_parser = crate::parse_text)]
    pub revision: Vec<String>,
    #[arg(long, help = TAGS_HELP)]
    pub tags: bool,
    #[arg(long, help = ALWAYS_HELP)]
    pub always: bool,
    #[arg(long, help = LONG_HELP)]
    pub long: bool,
    #[arg(long, value_name = "N", help = ABBREV_HELP)]
    pub abbrev: Option<u32>,
    #[arg(long, help = EXACT_MATCH_HELP)]
    pub exact_match: bool,
    #[arg(long = "match", value_name = "GLOB", help = MATCH_HELP, value_parser = crate::parse_text)]
    pub matching: Vec<String>,
    #[arg(long = "exclude", value_name = "GLOB", help = EXCLUDE_HELP, value_parser = crate::parse_text)]
    pub excluding: Vec<String>,
    #[arg(
        long,
        value_name = "MARK",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = DEFAULT_DIRTY_MARK,
        help = DIRTY_HELP,
        value_parser = crate::parse_text
    )]
    pub dirty: Option<String>,
    #[arg(long, help = FIRST_PARENT_HELP)]
    pub first_parent: bool,
    #[arg(long, help = ALL_HELP)]
    pub all: bool,
    #[arg(long, help = CONTAINS_HELP)]
    pub contains: bool,
    #[arg(long, value_name = "N", help = CANDIDATES_HELP)]
    pub candidates: Option<u32>,
    #[arg(
        long,
        value_name = "MARK",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = DEFAULT_BROKEN_MARK,
        help = BROKEN_HELP,
        value_parser = crate::parse_text
    )]
    pub broken: Option<String>,
}

pub async fn run(target: &Target, args: DescribeArgs) -> Result<Output, Failure> {
    let DescribeArgs {
        revision,
        tags,
        always,
        long,
        abbrev,
        exact_match,
        matching,
        excluding,
        dirty,
        first_parent,
        all,
        contains,
        candidates,
        broken,
    } = args;
    let mut spec = DescribeSpec {
        revision: None,
        tags,
        always,
        long,
        abbrev,
        exact_match,
        matching,
        excluding,
        dirty,
        first_parent,
        all,
        contains,
        candidates,
        broken,
    };
    let revisions =
        if revision.is_empty() { vec![None] } else { revision.into_iter().map(Some).collect() };
    let mut names = Vec::with_capacity(revisions.len());
    let mut text = String::new();
    for revision in revisions {
        spec.revision = revision;
        let read = ReadOperation::Describe { spec: spec.clone() };
        match target.read(read).await?.into_describe()? {
            DescribeOutcome::Described(name) => {
                text.push_str(&name);
                text.push('\n');
                names.push(name);
            }
            DescribeOutcome::Refused(reason) => {
                return Err(Error::GitExit {
                    operation: DESCRIBE_OPERATION,
                    exit_code: REFUSAL_EXIT,
                    stdout: text,
                    stderr: format!("fatal: {reason}\n"),
                }
                .into());
            }
        }
    }
    match names.as_slice() {
        [name] => Output::new(COMMAND, &OperationResult { operation: COMMAND, data: name }, text),
        _ => Output::new(COMMAND, &OperationResult { operation: COMMAND, data: &names }, text),
    }
}
