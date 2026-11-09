use shared_errors::Error;

use crate::data_dir::app_data_dir;
use crate::output::{terminal_safe, write_error};

const NOTICE_PREFIX: &str = "notice: ";
const NOTICE_SUFFIX: &str = "\n";

pub fn announce() -> Result<(), Error> {
    let directory = app_data_dir()?;
    if !store::legacy_state_present(&directory)? {
        return Ok(());
    }
    let sql = store::open_peer_sql_store(&directory)?;
    let Some(notice) = sql.take_legacy_state_notice()? else {
        return Ok(());
    };
    write_error(
        std::io::stderr().lock(),
        terminal_safe(&format!("{NOTICE_PREFIX}{}{NOTICE_SUFFIX}", notice.summary())),
    )
}
