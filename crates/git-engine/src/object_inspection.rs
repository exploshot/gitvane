use std::io::{self, BufRead, Write};

use git2::{ObjectType, Repository};
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::file_inspection::{LARGE_FILE, MAX_FILE_BYTES, refused};
use crate::repository::{git_err, open_repository};
use crate::revision::{revparse_checked, revparse_named};
use crate::tree_search::collect_entries;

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

const BATCH_MISSING: &str = "missing";
const BATCH_AMBIGUOUS: &str = "ambiguous";

fn batch_failure(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::BrokenPipe => Error::CliOutputClosed,
        _ => Error::Repo { operation: OPERATION, path: None, detail: error.to_string() },
    }
}

fn write_record(repo: &Repository, name: &[u8], sink: &mut impl Write) -> Result<(), Error> {
    let found = match std::str::from_utf8(name) {
        Ok(name) => revparse_named(repo, name),
        Err(_) => {
            Err(Error::RevisionInvalid { revision: String::from_utf8_lossy(name).into_owned() })
        }
    };
    let unresolved = match found {
        Ok(found) => {
            let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
            let object = odb.read(found.id()).map_err(|error| git_err(OPERATION, error))?;
            let kind = kind_name(Some(object.kind()), &found.id().to_string())?;
            return writeln!(sink, "{} {kind} {}", found.id(), object.len())
                .and_then(|()| sink.write_all(object.data()))
                .and_then(|()| sink.write_all(b"\n"))
                .map_err(batch_failure);
        }
        Err(Error::RevisionNotFound { .. } | Error::RevisionInvalid { .. }) => BATCH_MISSING,
        Err(Error::RevisionAmbiguous { .. }) => BATCH_AMBIGUOUS,
        Err(error) => return Err(error),
    };
    sink.write_all(name).and_then(|()| writeln!(sink, " {unresolved}")).map_err(batch_failure)
}

pub fn read_object_batch(
    repo_path: &str,
    names: impl BufRead,
    mut sink: impl Write,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    for name in names.split(b'\n') {
        write_record(&repo, &name.map_err(batch_failure)?, &mut sink)?;
        sink.flush().map_err(batch_failure)?;
    }
    Ok(())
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
        Some(tree) => collect_entries(&repo, tree, &[], false)?
            .iter()
            .map(|entry| {
                format!(
                    "{} {} {}{TREE_ENTRY_SEPARATOR}{}\n",
                    entry.mode, entry.kind, entry.oid, entry.path
                )
            })
            .collect(),
        None => {
            let raw = odb.read(found.id()).map_err(|error| git_err(OPERATION, error))?;
            String::from_utf8(raw.data().to_vec()).map_err(|_| refused(object, OBJECT_NOT_TEXT))?
        }
    };
    Ok(ObjectRead { kind: kind.to_owned(), pretty })
}
