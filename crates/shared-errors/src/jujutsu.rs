#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JujutsuRefusal {
    BookmarkConflicted,
    BookmarkNotInGit,
    CommitConflicted,
    CommitUndescribed,
    FilesInTheWay,
    GitPaused,
    OtherIndex,
    Published,
    StaleWorkingCopy,
    TooLarge,
    Unreadable,
    UnsupportedStore,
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
            Self::GitPaused => {
                "Git stopped here in the middle of an action; finish or stop it with Git first"
            }
            Self::OtherIndex => {
                "another version of jj works on this repository; GitVane only reads it"
            }
            Self::Published => "this commit is already published and stays as it is",
            Self::StaleWorkingCopy => {
                "the folder is behind the repository; bring it up to date first"
            }
            Self::TooLarge => "this Jujutsu content is too large to show",
            Self::Unreadable => "this Jujutsu repository could not be read",
            Self::UnsupportedStore => "this Jujutsu repository has a format GitVane does not know",
            Self::WorkspaceTaken => "a workspace with this name already exists",
        })
    }
}
