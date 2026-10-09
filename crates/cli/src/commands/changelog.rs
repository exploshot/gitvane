use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use shared_errors::Error;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "changelog";
const INVALID_RANGE: &str = "range must be FROM..TO";
const RANGE_SEPARATOR: &str = "..";

pub fn parse_range(value: &str) -> Result<String, Error> {
    let (from, to) = value
        .split_once(RANGE_SEPARATOR)
        .ok_or_else(|| Error::Validation { reason: INVALID_RANGE.to_owned() })?;
    if from.is_empty()
        || to.is_empty()
        || from.ends_with('.')
        || to.starts_with('.')
        || to.contains(RANGE_SEPARATOR)
    {
        return Err(Error::Validation { reason: INVALID_RANGE.to_owned() });
    }
    Ok(value.to_owned())
}

pub async fn run(target: &Target, range: &str) -> Result<Output, Failure> {
    let (from_ref, to_ref) = range
        .split_once(RANGE_SEPARATOR)
        .ok_or_else(|| Error::Validation { reason: INVALID_RANGE.to_owned() })?;
    let result = target
        .read(ReadOperation::Changelog { from_ref: from_ref.to_owned(), to_ref: to_ref.to_owned() })
        .await?;
    let ReadResult::Changelog(report) = &result else {
        return Err(result_mismatch(COMMAND));
    };
    Output::new(COMMAND, &result, report.markdown.clone())
}
