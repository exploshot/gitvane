use std::fs::Metadata;
use std::io;

use shared_types::SubmoduleRefusal;

use super::safe_read::Located;

pub fn opened_file(located: Located) -> Result<std::fs::File, SubmoduleRefusal> {
    match located {
        Located::Opened(file) => Ok(file),
        Located::Absent | Located::Unreadable => Err(SubmoduleRefusal::GitdirUnreadable),
        Located::Symlink => Err(SubmoduleRefusal::GitdirIsSymlink),
        Located::Refused => Err(SubmoduleRefusal::GitdirEscapesRepository),
    }
}

pub fn is_directory(metadata: io::Result<Metadata>) -> Result<bool, SubmoduleRefusal> {
    metadata.map(|metadata| metadata.is_dir()).map_err(|_| SubmoduleRefusal::GitdirUnreadable)
}
