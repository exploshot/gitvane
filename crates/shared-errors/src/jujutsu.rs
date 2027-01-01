#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JujutsuRefusal {
    BookmarkConflicted,
    BookmarkNotInGit,
    CommitConflicted,
    CommitUndescribed,
    FilesInTheWay,
    ForcedBranch,
    GitPaused,
    OtherIndex,
    PruneWorkspaces,
    Published,
    StaleWorkingCopy,
    StartConflicted,
    TooLarge,
    Unreadable,
    Unrecorded,
    UnsupportedStore,
    WorkspaceInUse,
    WorkspaceTaken,
}

impl std::fmt::Display for JujutsuRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::BookmarkConflicted => {
                "this branch points to several commits; move it to one of them first"
            }
            Self::BookmarkNotInGit => "Git does not accept this branch name here",
            Self::CommitConflicted => "a commit to push has conflicts; solve them first",
            Self::CommitUndescribed => "a commit to push has no message; write one first",
            Self::FilesInTheWay => {
                "this commit brings files that lie here untracked; move them first"
            }
            Self::ForcedBranch => "a Jujutsu repository does not move a branch that exists",
            Self::GitPaused => {
                "Git stopped here in the middle of an action; finish or stop it with Git first"
            }
            Self::OtherIndex => {
                "another version of jj works on this repository; GitVane only reads it"
            }
            Self::PruneWorkspaces => {
                "a Jujutsu repository is not pruned; remove each missing workspace itself"
            }
            Self::Published => "this commit is already published and stays as it is",
            Self::StaleWorkingCopy => {
                "the folder is behind the repository; bring it up to date first"
            }
            Self::StartConflicted => "the commit to start at has conflicts; solve them first",
            Self::TooLarge => "this Jujutsu content is too large to show",
            Self::Unreadable => "this Jujutsu repository could not be read",
            Self::Unrecorded => "Jujutsu cannot record everything in this folder, so it stays",
            Self::UnsupportedStore => "this Jujutsu repository has a format GitVane does not know",
            Self::WorkspaceInUse => "the main workspace and the one you are in cannot be removed",
            Self::WorkspaceTaken => "a workspace with this name already exists",
        })
    }
}
