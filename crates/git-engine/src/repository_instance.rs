use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::Path;

use shared_errors::Error;

const REPOSITORY_ID_FILE: &str = "gitvane-repository-id";
const REPOSITORY_ID_BYTES: usize = 16;
const REPOSITORY_ID_LENGTH: usize = REPOSITORY_ID_BYTES * 2;
const OPERATION: &str = "repository_instance_id";
const DAMAGED_ID: &str = "the file is damaged; delete it to get a new id";

pub fn repository_instance_id(common: &Path) -> Result<Option<String>, Error> {
    let path = common.join(REPOSITORY_ID_FILE);
    read_or_create(&path).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(path),
        detail: error.to_string(),
    })
}

fn read_or_create(path: &Path) -> io::Result<Option<String>> {
    if let Some(id) = read(path)? {
        return Ok(Some(id));
    }
    let mut nonce = [0_u8; REPOSITORY_ID_BYTES];
    getrandom::fill(&mut nonce).map_err(|error| io::Error::other(error.to_string()))?;
    let id = format!("{:032x}", u128::from_be_bytes(nonce));
    match crate::atomic_write::publish(path, id.as_bytes(), true) {
        Ok(()) => Ok(Some(id)),
        Err(error) => match error.kind() {
            ErrorKind::AlreadyExists => read(path),
            ErrorKind::PermissionDenied
            | ErrorKind::ReadOnlyFilesystem
            | ErrorKind::Unsupported => Ok(None),
            _ => Err(error),
        },
    }
}

fn read(path: &Path) -> io::Result<Option<String>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() == REPOSITORY_ID_LENGTH as u64 => {}
        Ok(_) => return Err(io::Error::new(ErrorKind::InvalidData, DAMAGED_ID)),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut id = String::new();
    File::open(path)?.take(REPOSITORY_ID_LENGTH as u64).read_to_string(&mut id)?;
    if id.len() == REPOSITORY_ID_LENGTH && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(Some(id))
    } else {
        Err(io::Error::new(ErrorKind::InvalidData, DAMAGED_ID))
    }
}
