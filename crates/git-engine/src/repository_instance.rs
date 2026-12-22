use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::path::Path;

use shared_errors::Error;

const REPOSITORY_ID_FILE: &str = "gitvane-repository-id";
const REPOSITORY_ID_BYTES: usize = 16;
const REPOSITORY_ID_LENGTH: usize = REPOSITORY_ID_BYTES * 2;
const OPERATION: &str = "repository_instance_id";
const DAMAGED_ID: &str = "the file is damaged; deleting it gives the repository a new id, and its \
                          trusted devices and space link must be set up again";
const HEAD_FILE: &str = "HEAD";

pub fn repository_instance_id(common: &Path) -> Result<Option<String>, Error> {
    let path = common.join(REPOSITORY_ID_FILE);
    read_or_create(common, &path).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(path),
        detail: error.to_string(),
    })
}

fn read_or_create(common: &Path, path: &Path) -> io::Result<Option<String>> {
    if let Some(id) = read(path)? {
        return Ok(Some(id));
    }
    let mut nonce = [0_u8; REPOSITORY_ID_BYTES];
    getrandom::fill(&mut nonce).map_err(|error| io::Error::other(error.to_string()))?;
    let id = format!("{:032x}", u128::from_be_bytes(nonce));
    let permissions = fs::metadata(common.join(HEAD_FILE))?.permissions();
    match crate::atomic_write::publish_new_with(path, id.as_bytes(), permissions) {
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
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() == REPOSITORY_ID_LENGTH as u64 => {}
        Ok(_) => return Err(io::Error::new(ErrorKind::InvalidData, DAMAGED_ID)),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::PermissionDenied => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut id = String::new();
    file.take(REPOSITORY_ID_LENGTH as u64).read_to_string(&mut id)?;
    if id.len() == REPOSITORY_ID_LENGTH && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(Some(id))
    } else {
        Err(io::Error::new(ErrorKind::InvalidData, DAMAGED_ID))
    }
}
