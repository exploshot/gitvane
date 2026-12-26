#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LfsDownloadRefusal {
    #[error("the Git LFS address for this repository is not https")]
    EndpointNotHttps,
    #[error("the Git LFS address for this repository is invalid")]
    EndpointInvalid,
    #[error("the repository names another Git LFS address; GitVane does not follow it on its own")]
    RepositoryNamesOtherServer,
    #[error(
        "this remote uses SSH; connect an account for its server, or set lfs.url to an https address in your Git configuration"
    )]
    SshNeedsAccount,
    #[error("this repository has no remote to load the file from")]
    NoRemote,
    #[error("this is not a Git LFS pointer")]
    NotAPointer,
    #[error("the file is larger than the limit for this download")]
    TooLarge,
    #[error("the server does not have this file")]
    NotOnServer,
    #[error("the server did not accept the sign-in for this repository")]
    SignInRefused,
    #[error("the signed-in account does not have rights to this file")]
    AccessRefused,
    #[error("the server is rate-limiting these requests; try again later")]
    RateLimited,
    #[error("the server's answer is not a valid Git LFS batch reply")]
    AnswerInvalid,
    #[error("the storage address is not allowed")]
    StorageAddressRefused,
    #[error("the storage host needs permission for this download on a private network")]
    StorageNeedsConsent,
    #[error(
        "the Git LFS server named by the repository is inside a private network; permission is required for this download"
    )]
    RepositoryServerInside,
    #[error("the storage answer named headers GitVane does not send")]
    StorageHeadersRefused,
    #[error("the storage server refused the download")]
    StorageRefused,
    #[error("the downloaded file does not match the one recorded in the repository")]
    ContentMismatch,
    #[error("the download timed out")]
    TimedOut,
    #[error("the server could not be reached")]
    Unreachable,
    #[error("this object is already downloading")]
    AlreadyRunning,
    #[error("too many Git LFS downloads are already waiting")]
    TooManyWaiting,
    #[error("the Git LFS store is unsafe to write to")]
    StoreUnsafe,
    #[error("the disk is full")]
    StoreFull,
    #[error("the list of Git LFS files that were not downloaded could not be saved")]
    LeftListNotKept,
    #[error(
        "the remote workspace names a Git LFS server; permission is required for this download"
    )]
    RemoteNeedsConsent,
    #[error(
        "the remote workspace names a Git LFS server inside a private network; permission is required for this download"
    )]
    RemoteInsideNeedsConsent,
    #[error(
        "the remote computer does not download Git LFS files; use Download on the file in GitVane"
    )]
    RemoteWorkspace,
    #[error("the .lfsconfig file of this repository could not be read, so nothing is downloaded")]
    SettingsUnreadable,
    #[error(
        "the Git configuration only allows Git LFS transfers over SSH, which GitVane does not have"
    )]
    TransferUnsupported,
    #[error(
        "the address is on this computer or in a private network that is not the one of the repository's server"
    )]
    AddressNotAllowed,
    #[error("the server only accepts a Negotiate or NTLM sign-in, which GitVane does not have")]
    SignInUnsupported,
}
