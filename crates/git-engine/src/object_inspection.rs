use git2::ObjectType;
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::file_inspection::{LARGE_FILE, MAX_FILE_BYTES, refused, utf8_path};
use crate::repository::{git_err, open_repository};
use crate::revision::revparse_checked;

const OPERATION: &str = "object_inspection";
const OBJECT_NOT_TEXT: &str = "object is not UTF-8 text";
const OBJECT_KIND_UNKNOWN: &str = "object type is unknown";
const TREE_ENTRY_SEPARATOR: char = '\t';

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectRead {
    pub kind: String,
    pub pretty: String,
}

pub(crate) fn kind_name(kind: Option<ObjectType>, object: &str) -> Result<&'static str, Error> {
    kind.map(|kind| kind.str()).ok_or_else(|| refused(object, OBJECT_KIND_UNKNOWN))
}

fn tree_line(entry: &git2::TreeEntry<'_>) -> Result<String, Error> {
    Ok(format!(
        "{:06o} {} {}{TREE_ENTRY_SEPARATOR}{}\n",
        entry.filemode(),
        kind_name(entry.kind(), &entry.id().to_string())?,
        entry.id(),
        utf8_path(entry.name_bytes())?
    ))
}

pub fn read_object(repo_path: &str, object: &str, content: bool) -> Result<ObjectRead, Error> {
    let repo = open_repository(repo_path)?;
    let found = revparse_checked(&repo, object)?;
    let kind = kind_name(found.kind(), object)?;
    if !content {
        return Ok(ObjectRead { kind: kind.to_owned(), pretty: String::new() });
    }
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let (size, _) = odb.read_header(found.id()).map_err(|error| git_err(OPERATION, error))?;
    if size > MAX_FILE_BYTES {
        return Err(refused(object, LARGE_FILE));
    }
    let pretty = match found.as_tree() {
        Some(tree) => tree.iter().map(|entry| tree_line(&entry)).collect::<Result<String, _>>()?,
        None => {
            let raw = odb.read(found.id()).map_err(|error| git_err(OPERATION, error))?;
            String::from_utf8(raw.data().to_vec()).map_err(|_| refused(object, OBJECT_NOT_TEXT))?
        }
    };
    Ok(ObjectRead { kind: kind.to_owned(), pretty })
}
