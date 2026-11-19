use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use shared_errors::Error;
pub use workspace_runtime::app_data::*;

static LEGACY_NOTICE_ANNOUNCED: AtomicBool = AtomicBool::new(false);

pub fn app_data_dir() -> Result<PathBuf, Error> {
    let directory = workspace_runtime::app_data::app_data_dir()?;
    if !LEGACY_NOTICE_ANNOUNCED.swap(true, Ordering::SeqCst) {
        crate::legacy_state::announce(&directory)?;
    }
    Ok(directory)
}
