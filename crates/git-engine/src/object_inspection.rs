use git2::ObjectType;
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::repository::{git_err, open_repository};
use crate::revision::revparse_checked;

const OPERATION: &str = "object_inspection";
pub(crate) const MAX_OBJECT_BYTES: usize = 1024 * 1024;
pub(crate) const OBJECT_TOO_LARGE: &str = "object exceeds the inspection size limit";
const OBJECT_NOT_TEXT: &str = "object is not UTF-8 text";
const OBJECT_KIND_UNKNOWN: &str = "object type is unknown";
const NON_UTF8_PATH: &str = "tracked path is not UTF-8";
const TREE_ENTRY_SEPARATOR: char = '\t';

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectRead {
    pub kind: String,
    pub pretty: String,
}

pub(crate) fn refused(path: &str, reason: &'static str) -> Error {
    Error::FileInspectionRefused { path: path.to_owned(), reason }
}

pub(crate) fn kind_name(kind: Option<ObjectType>, object: &str) -> Result<&'static str, Error> {
    kind.map(|kind| kind.str()).ok_or_else(|| refused(object, OBJECT_KIND_UNKNOWN))
}

pub(crate) fn utf8_path(raw: &[u8]) -> Result<String, Error> {
    std::str::from_utf8(raw)
        .map(str::to_owned)
        .map_err(|_| refused(&String::from_utf8_lossy(raw), NON_UTF8_PATH))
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

pub fn read_object(repo_path: &str, object: &str) -> Result<ObjectRead, Error> {
    let repo = open_repository(repo_path)?;
    let found = revparse_checked(&repo, object)?;
    let kind = kind_name(found.kind(), object)?;
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let (size, _) = odb.read_header(found.id()).map_err(|error| git_err(OPERATION, error))?;
    if size > MAX_OBJECT_BYTES {
        return Err(refused(object, OBJECT_TOO_LARGE));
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
