use crate::render_conflict_paths;

// see NGG-296: refusals for the stash save/apply/pop/drop mutation
// chokepoint, mirroring SubtreeMutationRefusal's shape.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StashMutationRefusal {
    #[error("no local changes to stash")]
    NoLocalChanges,
    #[error("stash index {index} is out of range ({count} stash(es) present)")]
    IndexOutOfRange { index: usize, count: usize },
    #[error("stash apply conflicted in {}", render_conflict_paths(paths))]
    ConflictsOnApply { paths: Vec<String> },
    #[error(
        "local changes to {} would be overwritten by stash apply",
        render_conflict_paths(paths)
    )]
    LocalChangesWouldBeOverwritten { paths: Vec<String> },
    #[error("cannot stash: {path} is an intent-to-add entry; add or reset it first")]
    IntentToAddEntry { path: String },
    #[error("commit identity is not configured")]
    MissingIdentity,
    // see NGG-296: the stash at `index` was resolved by the caller against
    // an oid that no longer matches, e.g. another tab or the CLI prepended
    // a new stash entry between listing and acting.
    #[error("stash at index {index} moved: expected {expected_oid}, found {actual_oid}")]
    EntryMoved { index: usize, expected_oid: String, actual_oid: String },
}
