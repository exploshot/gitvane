use super::*;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SplitState {
    pub(super) index_before: Option<String>,
    pub(super) index_after: Option<String>,
}

pub(super) fn index_image(repo: &Repository) -> Result<Option<String>, Error> {
    let index = repo.index().map_err(git_error)?;
    let path = index.path().ok_or_else(|| invalid(MALFORMED_MANIFEST))?;
    match std::fs::read(path) {
        Ok(bytes) => repo.blob(&bytes).map(|oid| Some(oid.to_string())).map_err(git_error),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(crate::ref_ledger::io_error(OPERATION, path, error)),
    }
}

pub(super) fn entry_tree<'repo>(
    repo: &'repo Repository,
    message: &UndoMessage,
) -> Result<git2::Tree<'repo>, Error> {
    let Some(split) = &message.split else {
        return empty_tree(repo);
    };
    let mut tree = repo.treebuilder(None).map_err(git_error)?;
    for (name, oid, mode) in [
        ("index-before", split.index_before.as_deref(), 0o100644),
        ("index-after", split.index_after.as_deref(), 0o100644),
    ] {
        if let Some(oid) = oid {
            tree.insert(name, Oid::from_str(oid).map_err(git_error)?, mode).map_err(git_error)?;
        }
    }
    repo.find_tree(tree.write().map_err(git_error)?).map_err(git_error)
}

pub(crate) fn begin_split_undo(
    path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<PendingUndo, Error> {
    let repo = open_repository(path)?;
    let split = SplitState { index_before: index_image(&repo)?, index_after: None };
    begin_undo_with_split(
        path,
        UndoScope {
            kind: UndoKind::Commit,
            label: "Split changes".to_owned(),
            head: true,
            branches: Vec::new(),
            tags: Vec::new(),
            stash: false,
            continuation: false,
        },
        environment,
        Some(split),
    )?
    .ok_or_else(|| invalid(MALFORMED_MANIFEST))
}

pub(crate) fn split_recovery_id(pending: &PendingUndo) -> String {
    pending.entry_id.clone()
}
