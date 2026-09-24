use std::collections::BTreeSet;

use git2::{Index, IndexConflict, IndexEntry};
use shared_errors::Error;

pub(crate) const NON_UTF8_CONFLICT_PATH: &str = "conflicted path is not UTF-8";
const NON_UTF8_CONFLICT_PATH_SEPARATOR: &str = ": ";

pub(crate) fn conflict_path_utf8_detail(detail: &str) -> Option<&str> {
    detail.strip_prefix(NON_UTF8_CONFLICT_PATH)?.strip_prefix(NON_UTF8_CONFLICT_PATH_SEPARATOR)
}

pub(crate) fn first_conflict_side_entry(conflict: &IndexConflict) -> Option<&IndexEntry> {
    conflict.our.as_ref().or(conflict.their.as_ref()).or(conflict.ancestor.as_ref())
}

pub(crate) fn conflicted_index_paths(
    index: &Index,
    operation: &'static str,
) -> Result<BTreeSet<String>, Error> {
    let git_error =
        |error: git2::Error| Error::Git { operation, detail: error.message().to_string() };
    let mut paths = BTreeSet::new();
    for conflict in index.conflicts().map_err(git_error)? {
        let conflict = conflict.map_err(git_error)?;
        for entry in [conflict.ancestor, conflict.our, conflict.their].into_iter().flatten() {
            let path = std::str::from_utf8(&entry.path).map_err(|err| Error::Git {
                operation,
                detail: format!("{NON_UTF8_CONFLICT_PATH}{NON_UTF8_CONFLICT_PATH_SEPARATOR}{err}"),
            })?;
            paths.insert(path.to_string());
        }
    }
    Ok(paths)
}
