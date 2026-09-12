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
    #[error("commit identity is not configured")]
    MissingIdentity,
}
