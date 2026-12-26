use shared_errors::RemoteCloneRefusal;
use shared_types::remote_clone::{CloneFailure, CloneTransport};

pub const SOURCE_MENU: &str = "More ways to add a repository";
pub const SOURCE_REMOTE: &str = "Remote";
pub const SOURCE_CLONE: &str = "Clone";
pub const SOURCE_CLONE_FROM_URL: &str = "Clone from URL…";
pub const SOURCE_CLONE_FROM_FORGE: &str = "Clone from forge…";
pub const CLONE_TITLE: &str = "Clone a repository";
pub const CLONE_URL: &str = "Repository URL";
pub const CLONE_URL_PLACEHOLDER: &str = "https://host/owner/repository.git";
pub const CLONE_DESTINATION: &str = "Destination folder";
pub const CLONE_DESTINATION_PLACEHOLDER: &str = "/path/to/folder";
pub const CLONE_DEFAULT_FOLDER: &str = "Development";
pub const CLONE_FOLDER_WILL_BE_CREATED: &str = "This folder will be created";
pub const CLONE_NAME: &str = "Repository name";
pub const CLONE_NAME_PLACEHOLDER: &str = "Derived from the URL";
pub const CLONE_HOME_UNAVAILABLE: &str =
    "The home folder is unavailable; choose a destination folder.";
pub const CLONE_FOLDER_INVALID: &str = "Enter a destination folder.";
pub const CLONE_NAME_INVALID: &str = "Enter a repository name without slashes.";
pub const CLONE_URL_HINT: &str = "Paste an https or ssh URL.";
pub const CLONE_HINT_SSH: &str = "SSH address";
pub const CLONE_HINT_HTTPS: &str = "HTTPS address";
pub const CLONE_HINT_LOCAL: &str = "A folder on this computer";
pub const CLONE_FORGE_GITHUB: &str = "GitHub";
pub const CLONE_FORGE_GITLAB: &str = "GitLab";
pub const CLONE_FORGE_FORGEJO: &str = "Forgejo";
pub const CLONE_HISTORY_FULL: &str = "Full history";
pub const CLONE_HISTORY_SHALLOW: &str = "Shallow (latest commit)";
pub const CLONE_BROWSE: &str = "Browse…";
pub const CLONE_BROWSE_PROMPT: &str = "Choose clone location";
pub const CLONE_TARGET_LOCAL: &str = "Local";
pub const CLONE_TARGET_REMOTE: &str = "Remote";
pub const CLONE_REMOTE_NO_SESSION: &str = "Connect to a remote host to clone on it.";
pub const CLONE_REMOTE_CONNECT: &str = "Connect";
pub const REMOTE_SESSIONS_FAILED: &str = "Could not read the remote sessions.";
pub const CLONE_DESTINATION_MISMATCH: &str =
    "Remote clone destination differs from the requested one.";
pub const CLONE_CANCEL_FAILED: &str = "Could not cancel the clone.";
pub const CLONE_CANCEL_TOO_LATE: &str = "The clone is already past the point where it can stop.";
pub const CLONE_START_FAILED: &str = "Could not start the clone.";
pub const CLONE_RECORD_FAILED: &str = "Cloned repository could not be added to recents.";
pub const CLONE_PROGRESS_LOST: &str = "Clone progress notifications unavailable.";
pub const JOB_CLONING: &str = "Cloning repository";
pub const REMOTE_TITLE: &str = "Connect to a remote host";
pub const REMOTE_HOST: &str = "Host";
pub const REMOTE_HOST_PLACEHOLDER: &str = "box-96core";
pub const REMOTE_USER: &str = "User";
pub const REMOTE_USER_PLACEHOLDER: &str = "optional";
pub const REMOTE_PORT: &str = "Port";
pub const REMOTE_PORT_PLACEHOLDER: &str = "From SSH config (default 22)";
pub const REMOTE_PATH: &str = "Repository path";
pub const REMOTE_PATH_PLACEHOLDER: &str = "/home/user/project";
pub const REMOTE_LABEL: &str = "Label";
pub const REMOTE_LABEL_PLACEHOLDER: &str = "Repository name";
pub const REMOTE_CONNECT: &str = "Connect";
pub const REMOTE_CONNECT_FAILED: &str = "Could not connect to the remote host.";
pub const REMOTE_HOST_INVALID: &str = "Host must be 1-253 bytes: letters, digits, \".\", \"_\", \"-\", and must not start with \"-\".";
pub const REMOTE_PORT_INVALID: &str = "Port must be between 1 and 65535.";
pub const REMOTE_PATH_INVALID: &str =
    "Repository path must be absolute, under 4096 bytes, without \".\" or \"..\" segments.";
pub const REMOTE_LABEL_INVALID: &str = "Label must be 1-256 characters with no control characters.";
pub const REMOTE_USER_INVALID: &str =
    "User must be 1-64 bytes: letters, digits, \".\", \"_\", \"-\", and must not start with \"-\".";
pub const REMOTE_SEARCH: &str = "Search hosts";
pub const REMOTE_SEARCH_PLACEHOLDER: &str = "Search SSH hosts";
pub const REMOTE_HOSTS_EMPTY: &str = "No hosts found in your SSH config.";
pub const REMOTE_HOSTS_NO_MATCH: &str = "No host matches your search.";
pub const REMOTE_MANUAL_ENTRY: &str = "Enter a host manually";
pub const REMOTE_CHANGE_HOST: &str = "Change host";
pub const REMOTE_BACK_TO_HOSTS: &str = "Back to hosts";
pub const REMOTE_BROWSE: &str = "Browse";
pub const REMOTE_PARENT_DIRECTORY: &str = "..";
pub const REMOTE_DIRECTORIES_EMPTY: &str = "No subdirectories.";
pub const REMOTE_HIDDEN_ENTRIES_HINT: &str =
    "Files and symlinks are not shown here — type the exact path if you need one.";
pub const REMOTE_DIRECTORIES_TRUNCATED: &str =
    "More subdirectories than shown. Type the path instead.";
pub const FILE_LIST_TRUNCATED: &str = "Only the first files are listed";
pub const REMOTE_HOSTS_FAILED: &str = "Could not read the SSH config hosts.";
pub const REMOTE_REPOSITORY_BADGE: &str = "repository";
pub const REMOTE_DIRECTORY_FAILED: &str = "Could not list the remote directory.";
pub const JOB_LISTING_HOSTS: &str = "Reading SSH config hosts";
pub const JOB_LISTING_DIRECTORY: &str = "Listing remote directory";
pub const JOB_RESOLVING_SSH_USER: &str = "Reading the SSH user";
pub const REMOTE_USER_FAILED: &str = "Could not read the SSH user for this host.";
const REMOTE_EFFECTIVE_USER_PREFIX: &str = "SSH user: ";

pub fn remote_effective_user(user: &str) -> String {
    format!("{REMOTE_EFFECTIVE_USER_PREFIX}{user}")
}

pub fn clone_hint(forge: &str, transport: &str) -> String {
    format!("{forge} · {transport}")
}

pub fn clone_hint_forge_unrecognised(transport: &str) -> String {
    format!("{transport} · forge not recognised")
}

pub fn clone_refusal(reason: &RemoteCloneRefusal) -> &'static str {
    match reason {
        RemoteCloneRefusal::UnsupportedTransport => {
            "This kind of address is not supported. Use https://, ssh://, git@host:owner/name, \
             file:// or a folder path."
        }
        RemoteCloneRefusal::InvalidUrl => {
            "This is not a complete repository address. Use https://, ssh://, \
             git@host:owner/name or a folder path."
        }
        RemoteCloneRefusal::EmbeddedCredentials => {
            "Remove the user name and password from the address."
        }
        RemoteCloneRefusal::InvalidDestination => "Choose another destination folder or name.",
        RemoteCloneRefusal::ConsentDeclined => "The destination folder was not confirmed.",
        RemoteCloneRefusal::JobCapacity => {
            "Too many clones are running. Wait for one to finish, then retry."
        }
        RemoteCloneRefusal::InvalidSchemaVersion
        | RemoteCloneRefusal::InvalidFrame
        | RemoteCloneRefusal::StaleSequence
        | RemoteCloneRefusal::StageRegressed
        | RemoteCloneRefusal::TerminalAlreadyDelivered => {
            "Progress of the clone was lost. Check the destination folder before retrying."
        }
    }
}

pub const CLONE_CHECKOUT_FAILED: &str = "The repository was cloned, but its files could not be checked out. Open it and retry the checkout.";

pub const CLONE_SSH_KEY_REJECTED: &str = "The clone did not finish: the SSH key was not accepted.";

pub fn clone_failure(failure: CloneFailure, transport: CloneTransport) -> &'static str {
    match failure {
        CloneFailure::AuthenticationRejected if transport == CloneTransport::Ssh => {
            CLONE_SSH_KEY_REJECTED
        }
        CloneFailure::DestinationRefused => "The destination path was refused.",
        CloneFailure::DestinationConflict => "Something already exists at that destination.",
        CloneFailure::AuthenticationRejected => {
            "The clone needs a sign-in with access to the repository."
        }
        CloneFailure::HostUnreachable => "The repository could not be reached during the clone.",
        CloneFailure::LocalNetworkUnreachable => {
            "The repository could not be reached during the clone. macOS may be blocking GitVane, \
             see System Settings > Privacy & Security > Local Network."
        }
        CloneFailure::GitFailed => "The clone did not finish.",
        CloneFailure::HostKeyUntrusted => "The clone did not finish: the host key is not trusted.",
        CloneFailure::DaemonRefused => "The local clone request was refused.",
    }
}
