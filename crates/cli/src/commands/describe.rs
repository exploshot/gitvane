use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use clap::Args;
use git_engine::{DESCRIBE_OPERATION, DescribeOutcome, DescribeSpec};
use shared_errors::Error;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = DESCRIBE_OPERATION;
const REFUSAL_EXIT: u8 = 128;
const DEFAULT_DIRTY_MARK: &str = "-dirty";
const REVISION_HELP: &str = "Revision to name; HEAD when left out";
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
    pub revision: Option<String>,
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
    } = args;
    let spec = DescribeSpec {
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
    };
    match target.read(ReadOperation::Describe { spec }).await?.into_describe()? {
        DescribeOutcome::Described(name) => {
            let text = format!("{name}\n");
            Output::new(COMMAND, &OperationResult { operation: COMMAND, data: name }, text)
        }
        DescribeOutcome::Refused(reason) => Err(Error::GitExit {
            operation: DESCRIBE_OPERATION,
            exit_code: REFUSAL_EXIT,
            stdout: String::new(),
            stderr: format!("fatal: {reason}\n"),
        }
        .into()),
    }
}
