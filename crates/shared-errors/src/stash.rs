use crate::render_conflict_paths;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexMark {
    AssumeUnchanged,
    SkipWorktree,
    SparseCheckout,
}

const CLEAR_REMEDY: &str = "clear the mark or undo the change, then stash again";
const SPARSE_REMEDY: &str = "sparse checkout sets this mark on the files it leaves out, so it \
                             stays; move the changed file out of the repository folder or undo \
                             the change, then stash again";

impl IndexMark {
    fn remedy(self) -> &'static str {
        match self {
            Self::AssumeUnchanged | Self::SkipWorktree => CLEAR_REMEDY,
            Self::SparseCheckout => SPARSE_REMEDY,
        }
    }
}

impl std::fmt::Display for IndexMark {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::AssumeUnchanged => "assume-unchanged",
            Self::SkipWorktree | Self::SparseCheckout => "skip-worktree",
        })
    }
}

// Refusals for the stash save/apply/pop/drop mutation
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
    #[error(
        "cannot stash: {} changed but is marked {mark}, so the change would be lost; {}",
        render_conflict_paths(paths),
        mark.remedy()
    )]
    MarkedFilesChanged { mark: IndexMark, paths: Vec<String> },
    #[error(
        "cannot stash: {} is in an untracked folder that would be deleted, and the stash does not \
         save it; stage the folder first, or move the file out",
        render_conflict_paths(paths)
    )]
    UnsavedFilesInUntrackedFolder { paths: Vec<String> },
    #[error(
        "cannot stash: the stash would replace or delete {} without saving it; commit it or move \
         it away first",
        render_conflict_paths(paths)
    )]
    UntrackedFilesReplaced { paths: Vec<String> },
    #[error(
        "cannot stash: {} was renamed by upper and lower case only and then changed, and the \
         stash would not save the change; commit the rename first",
        render_conflict_paths(paths)
    )]
    RenamedFileChanged { paths: Vec<String> },
    #[error(
        "the stash was not applied and is kept: the repository already holds {} with other \
         content; move or rename it first",
        render_conflict_paths(paths)
    )]
    UntrackedFilesAlreadyTracked { paths: Vec<String> },
    #[error("cannot stash: {} has a conflict; resolve it first", render_conflict_paths(paths))]
    PathsConflicted { paths: Vec<String> },
    #[error(
        "cannot stash only these files: {} is a folder, a submodule, ignored, one half of a rename \
         or in the place of a folder or file; select both halves, or stash all changes",
        render_conflict_paths(paths)
    )]
    PathsNotSeparable { paths: Vec<String> },
    #[error(
        "cannot stash {}: the file is untracked and untracked files were not included",
        render_conflict_paths(paths)
    )]
    UntrackedNotIncluded { paths: Vec<String> },
    #[error(
        "stash {stash_oid} was saved, but {} changed while it was written and was left as it is",
        render_conflict_paths(paths)
    )]
    FilesChangedWhileSaved { stash_oid: String, paths: Vec<String> },
    // The stash at `index` was resolved by the caller against
    // an oid that no longer matches, e.g. another tab or the CLI prepended
    // a new stash entry between listing and acting.
    #[error("stash at index {index} moved: expected {expected_oid}, found {actual_oid}")]
    EntryMoved { index: usize, expected_oid: String, actual_oid: String },
}
