#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RevertFileRefusal {
    #[error("the file has local changes")]
    LocalChanges,
    #[error("the file has staged changes")]
    StagedChanges,
    #[error("something already exists at the restore path")]
    Occupied,
    #[error("submodules and directory entries cannot be reverted as files")]
    UnsupportedMode,
    #[error("the revisions do not describe a change to this file")]
    Unchanged,
    #[error("the path is unsafe to replace")]
    UnsafePath,
    #[error("download the old Git LFS content first")]
    LfsDownloadRequired,
    #[error("the stored old Git LFS content is damaged")]
    LfsDamaged,
    #[error("the file uses a filter or text encoding that GitVane cannot apply")]
    UnsupportedFilter,
    #[error("the path is inside a submodule or another repository")]
    InsideRepository,
    #[error("the file exceeds the recoverable discard size")]
    TooLarge,
}
