#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoreRefusal {
    NotOnThisComputer,
    SharedStore,
    TooLarge,
    Unreadable,
    UnknownFormat,
    VirtualFolder,
    InUse,
    NothingStaged,
    Stopped,
    Failed,
    HelperUnavailable,
    HelperNotInstalled,
    LinkInPath,
    PathRefused,
    NothingChanged,
    StagingUnfinished,
    DiscardUnfinished,
    HistoryMoved,
    CommitUnsettled,
    OutcomeUnknown,
    NoServer,
    HostNotConfirmed,
    NotSignedIn,
    NotAllowed,
    ServerUnreachable,
    UnprotectedAddress,
    Diverged,
    LocalChangeInTheWay,
    StagedInTheWay,
    FolderTaken,
    LinkedRepositoryArrives,
    PortNotNamed,
}

impl std::fmt::Display for LoreRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NotOnThisComputer => "this Lore content is not on this computer",
            Self::SharedStore => "this Lore repository keeps its content in a shared store",
            Self::TooLarge => "this Lore content is too large to show",
            Self::Unreadable => "this Lore repository could not be read",
            Self::UnknownFormat => {
                "this Lore repository has a format that GitVane does not know, so nothing was written"
            }
            Self::VirtualFolder => "this Lore repository shows its files through a virtual folder",
            Self::InUse => "another program is using this Lore repository",
            Self::NothingStaged => "nothing is staged in this Lore repository",
            Self::Stopped => "the work on this Lore repository was stopped",
            Self::Failed => "Lore could not finish the work",
            Self::HelperUnavailable => "the Lore helper program of GitVane could not run",
            Self::HelperNotInstalled => {
                "the program GitVane uses to change Lore repositories is not installed"
            }
            Self::LinkInPath => {
                "this path leads through a link, so nothing was changed; remove the link first, or, when staging, stage everything at once"
            }
            Self::PathRefused => "Lore does not take a path with such a name",
            Self::NothingChanged => "the work was cut short and nothing changed",
            Self::StagingUnfinished => {
                "the work was cut short after it changed what is staged, so look at the staged files"
            }
            Self::DiscardUnfinished => {
                "the discard was cut short, so some files may already be reset"
            }
            Self::HistoryMoved => {
                "the work was cut short and the history changed meanwhile, so look at the history"
            }
            Self::CommitUnsettled => {
                "the commit was cut short while it was saved; commit again before you stage anything else, then Lore finishes it or drops it"
            }
            Self::OutcomeUnknown => {
                "the work was cut short and it is not known what it changed, so look at the repository"
            }
            Self::NoServer => "this Lore repository names no server",
            Self::HostNotConfirmed => "GitVane has not talked to this server before, so confirm it first; your sign-in may be sent to it",
            Self::NotSignedIn => "this Lore server wants a valid sign-in",
            Self::NotAllowed => "this Lore server does not allow that with your sign-in",
            Self::ServerUnreachable => "the Lore server could not be reached",
            Self::UnprotectedAddress => "this address does not protect the connection, so GitVane sends no sign-in over it",
            Self::Diverged => "both this computer and the server have new revisions; GitVane cannot join them yet",
            Self::LocalChangeInTheWay => "the server changed a file that you changed here too, so nothing was pulled; commit or discard it first",
            Self::StagedInTheWay => "something is staged, so nothing was pulled; commit or unstage it first",
            Self::FolderTaken => "the folder for the clone already holds something",
            Self::LinkedRepositoryArrives => "the server adds or changes a linked repository, and GitVane cannot check its files yet, so nothing was pulled",
            Self::PortNotNamed => "this address leads to this computer but names no port, so add the port",
        })
    }
}
