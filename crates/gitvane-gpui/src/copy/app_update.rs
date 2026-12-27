pub const UPDATE_SECTION: &str = "New versions";
pub const UPDATE_AUTOMATIC_LABEL: &str = "Check for new versions";
pub const UPDATE_AUTOMATIC_HELP: &str = "Asks GitHub for new releases at start and daily, without an account or your data. Nothing downloads or installs by itself.";
pub const UPDATE_CHANNEL_LABEL: &str = "Update channel";
pub const UPDATE_CHANNEL_STABLE: &str = "Stable";
pub const UPDATE_CHANNEL_BETA: &str = "Beta";
pub const UPDATE_CHANNEL_HELP: &str =
    "Stable offers finished versions. Beta also offers pre-releases, always the higher version.";
pub const UPDATE_CHANNEL_WAITS: &str = "You run a beta. The next stable version is offered when it is \
     newer than this one.";
pub const UPDATE_CHECK_LABEL: &str = "Release list";
pub const UPDATE_CHECK_NOW: &str = "Check now";
pub const UPDATE_NEVER_CHECKED: &str = "Not checked yet";
pub const UPDATE_CHECKING: &str = "Checking";
pub const UPDATE_UP_TO_DATE: &str = "This is the newest version";
pub const UPDATE_NOT_PUBLISHED: &str = "No releases are published";
pub const UPDATE_CHECK_FAILED_LINE: &str = "The check failed; see Messages";
pub const JOB_CHECKING_UPDATE: &str = "Checking for new versions";
pub const UPDATE_CHECK_FAILED: &str = "Could not check for a new version";
pub const UPDATE_STORE_FAILED: &str = "The version check settings could not be saved or read";
pub const UPDATE_TITLE: &str = "New version";
pub const UPDATE_CLOSE: &str = "Close";
pub const UPDATE_SKIP: &str = "Skip this version";
pub const UPDATE_DOWNLOAD_DISK_IMAGE: &str = "Download disk image";
pub const UPDATE_DOWNLOAD_PACKAGE: &str = "Download package";
pub const UPDATE_OPEN_RELEASE: &str = "Open release page";
pub const UPDATE_COPY_RUN: &str = "Copy nix run command";
pub const UPDATE_COPY_PROFILE: &str = "Copy nix profile command";
pub const UPDATE_HOW_DISK_IMAGE: &str =
    "Download the disk image, open it and drag GitVane to Applications.";
pub const UPDATE_HOW_PACKAGE: &str = "Download the Debian package and install it.";
pub const UPDATE_HOW_RELEASE: &str = "Open the release page and download the new version there.";
pub const UPDATE_HOW_NIX: &str = "This copy runs from the Nix store. Use the line for how you installed GitVane, \
     then start it again:";
pub const UPDATE_OPEN_FAILED: &str =
    "Only addresses of the GitVane repository are opened from here";

pub fn update_available(version: &str) -> String {
    format!("{version} available")
}

pub fn update_last_checked(age: &str, outcome: Option<&str>) -> String {
    match outcome {
        Some(outcome) => format!("{outcome}. Checked {age}"),
        None => format!("Last checked {age}"),
    }
}
pub const UPDATE_INSTALL: &str = "Install and restart";
pub const UPDATE_HOW_INSTALL: &str = "Downloads the new version, checks it against SHA256SUMS, replaces the app and restarts. Settings and records are copied first.";
pub const UPDATE_UNSIGNED_NOTE: &str = "Releases are not signed by a developer yet: macOS does not \
     check the update itself, and it asks for keychain access again afterwards.";
pub const UPDATE_BLOCKED_NOT_BUNDLE: &str = "This copy is not an app bundle, so it cannot replace \
     itself.";
pub const UPDATE_BLOCKED_TRANSLOCATED: &str = "macOS runs this copy from a temporary place. Move \
     GitVane to Applications to install updates from here.";
pub const UPDATE_BLOCKED_READ_ONLY: &str = "GitVane runs from a read-only volume such as the disk \
     image. Copy it to Applications to install updates from here.";
pub const UPDATE_BLOCKED_NOT_WRITABLE: &str = "You may not change the folder GitVane is in, so it \
     cannot replace itself.";
pub const JOB_DOWNLOADING_UPDATE: &str = "Downloading the new version";
pub const UPDATE_INSTALL_FAILED: &str = "The new version could not be installed";
pub const UPDATE_DID_NOT_START: &str =
    "The update did not start. The previous version was restored.";
pub const UPDATE_BLOCKED_TITLE: &str = "The update did not start";
pub const UPDATE_BLOCKED_TEXT: &str = "The new version changed your saved GitVane data, so this \
     version cannot read it. Your repositories are not affected.";
pub const UPDATE_TRY_AGAIN: &str = "Try the new version again";

pub fn update_go_back(copied: &str) -> String {
    format!("Go back to the copy from {copied}")
}
pub const JOB_INSTALLING_UPDATE: &str = "Installing the new version";
pub const UPDATE_STARTING_TITLE: &str = "GitVane is already starting";
pub const UPDATE_STARTING_TEXT: &str = "It is finishing an update. Close this window and wait.";

pub fn update_set_aside(folder: &str) -> String {
    format!(
        "Going back does not delete the newer data: it is set aside in {folder}. What you changed \
         since the copy is not in the old data."
    )
}
pub const UPDATE_COPY_MISSING: &str = "The copy of the older data is missing, so there is nothing \
     to go back to.";
pub const UPDATE_BUSY_TITLE: &str = "Your GitVane data is in use";
pub const UPDATE_RETRY: &str = "Try again";
pub const UPDATE_QUIT: &str = "Quit";

pub const UPDATE_BUSY_OTHER: &str = "another program";

pub fn update_busy(holders: &str) -> String {
    let holders = match holders.is_empty() {
        true => UPDATE_BUSY_OTHER,
        false => holders,
    };
    format!("Close these and try again: {holders}")
}
pub const ALREADY_RUNNING_TITLE: &str = "GitVane is already running";
pub const ALREADY_RUNNING_TEXT: &str = "The running GitVane does not answer.";
pub const SECOND_START_UNHEARD: &str = "Starting GitVane again will not reach this window";

pub const CLI_LINK_LABEL: &str = "Command line tool (gv)";
pub const CLI_LINK_SET_UP: &str = "Set up gv";
pub const CLI_LINK_AGAIN: &str = "Set up again";
pub const CLI_LINK_REMOVE: &str = "Remove";
pub const CLI_LINK_COPY: &str = "Copy command";
pub const CLI_LINK_NOT_SET_UP: &str = "Not available in the terminal yet";
pub const CLI_LINK_NEEDS_COMMAND: &str = "No folder you may write to. Run this in the terminal:";
pub const CLI_LINK_MOVE_APP: &str = "Move GitVane to Applications first, then set up gv";
pub const CLI_LINK_DONE: &str = "The command line tool is set up";
pub const CLI_LINK_REMOVED: &str = "The command line tool was removed from the terminal";
pub const CLI_LINK_FAILED: &str = "The command line tool could not be changed";

pub fn cli_link_at(path: &str) -> String {
    format!("Set up at {path}")
}

pub fn cli_link_broken(path: &str) -> String {
    format!("{path} points to a moved or other GitVane")
}

pub fn cli_link_foreign(path: &str) -> String {
    format!("{path} is not from GitVane and stays as it is")
}
