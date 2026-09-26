use std::path::PathBuf;

use shared_errors::Result;

pub fn configure_for_desktop(executable: PathBuf) -> Result<()> {
    git_engine::structural_helper::configure_helper_executable(executable)
}
