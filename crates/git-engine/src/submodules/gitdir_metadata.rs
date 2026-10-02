use std::fs::Metadata;
use std::io;

use shared_types::SubmoduleRefusal;

pub fn is_directory(metadata: io::Result<Metadata>) -> Result<bool, SubmoduleRefusal> {
    metadata.map(|metadata| metadata.is_dir()).map_err(|_| SubmoduleRefusal::GitdirUnreadable)
}
