use std::path::Path;

use shared_errors::Error;

use crate::output::{terminal_safe, write_error};

const NOTICE_PREFIX: &str = "notice: ";
const WARNING_PREFIX: &str = "warning: legacy state notice unavailable: ";
const LINE_END: &str = "\n";

fn take_notice(directory: &Path) -> Result<Option<String>, Error> {
    Ok(store::take_legacy_state_notice(directory)?
        .map(|notice| texts::errors::shown(&notice.summary()).to_owned()))
}

pub fn announce(directory: &Path) -> Result<(), Error> {
    let line = match take_notice(directory) {
        Ok(Some(summary)) => format!("{NOTICE_PREFIX}{summary}{LINE_END}"),
        Ok(None) => return Ok(()),
        Err(error) => format!("{WARNING_PREFIX}{error}{LINE_END}"),
    };
    write_error(std::io::stderr().lock(), terminal_safe(&line))
}
