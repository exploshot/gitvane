use shared_errors::Error;

use crate::data_dir::app_data_dir;
use crate::output::{terminal_safe, write_error};

const NOTICE_PREFIX: &str = "notice: ";
const WARNING_PREFIX: &str = "warning: legacy state notice unavailable: ";
const LINE_END: &str = "\n";

fn take_notice() -> Result<Option<String>, Error> {
    let directory = app_data_dir()?;
    Ok(store::take_legacy_state_notice(&directory)?.map(|notice| notice.summary()))
}

pub fn announce() -> Result<(), Error> {
    let line = match take_notice() {
        Ok(Some(summary)) => format!("{NOTICE_PREFIX}{summary}{LINE_END}"),
        Ok(None) => return Ok(()),
        Err(error) => format!("{WARNING_PREFIX}{error}{LINE_END}"),
    };
    write_error(std::io::stderr().lock(), terminal_safe(&line))
}
