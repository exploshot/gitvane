use std::collections::HashSet;
use std::path::Path;

use engine_shared::JUJUTSU_DIRECTORY;
use shared_errors::Error;

use crate::repository::{git_err, open_for_configuration};

const DETECT_OPERATION: &str = "detect_jujutsu";

pub fn tracked_jujutsu_paths(directory: &Path) -> Result<HashSet<Vec<u8>>, Error> {
    let Some(repository) = open_for_configuration(directory)? else {
        return Ok(HashSet::new());
    };
    let index = repository.index().map_err(|error| git_err(DETECT_OPERATION, error))?;
    let control = JUJUTSU_DIRECTORY.as_bytes();
    Ok(index
        .iter()
        .map(|entry| entry.path.to_ascii_lowercase())
        .filter(|path| path.split(|byte| *byte == b'/').next() == Some(control))
        .collect())
}
