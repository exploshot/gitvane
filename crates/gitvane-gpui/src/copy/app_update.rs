pub const UPDATE_SECTION: &str = "New versions";
pub const UPDATE_AUTOMATIC_LABEL: &str = "Check for new versions";
pub const UPDATE_AUTOMATIC_HELP: &str = "Asks GitHub for the public release list shortly after start and once a day, without an account or any information about you. Nothing is downloaded or installed by itself.";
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
