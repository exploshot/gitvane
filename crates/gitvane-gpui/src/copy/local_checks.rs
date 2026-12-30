use super::{About, DOT_SEPARATOR};

pub const CHECKS_TITLE: &str = "Checks";
pub const CHECKS_EMPTY: &str = "No checks.";
pub const CHECKS_REMOTE: &str = "Not available for a remote repository";
pub const CHECKS_SET_UP: &str = "Set up checks";
pub const CHECKS_OPEN: &str = "Set up";
pub const CHECKS_CLOSE: &str = "Close";
pub const CHECK_NAME: &str = "Name";
pub const CHECK_COMMAND: &str = "Command";
pub const CHECK_MINUTES: &str = "Time limit (minutes)";
pub const CHECK_SAVE: &str = "Save";
pub const CHECK_REMOVE: &str = "Remove";
pub const JOB_LOADING_CHECKS: &str = "Loading checks";
pub const JOB_SAVING_CHECK: &str = "Saving check";
pub const JOB_REMOVING_CHECK: &str = "Removing check";
pub const CHECKS_FAILED: &str = "Could not change or load the checks";
pub const CHECKS_GROUP: &str = "local-checks";

pub const CHECKS_ABOUT: About = [
    "Commands that run in a virtual machine on the changes of a flow.",
    "A flow merges only after every check passed.",
    "A new repository has no checks.",
];
pub const CHECK_ROW_ABOUT: About = [
    "One check of this repository.",
    "Remove deletes it; flows no longer run it.",
    "No check exists until you save one.",
];
pub const CHECK_NAME_ABOUT: About = [
    "The name the check is listed and reported under.",
    "Saving a name that exists replaces that check.",
    "Empty until you type one.",
];
pub const CHECK_COMMAND_ABOUT: About = [
    "One shell line, run with sh in the repository folder.",
    "The check passes when the command ends without an error.",
    "Empty until you type one.",
];
pub const CHECK_MINUTES_ABOUT: About = [
    "How long the command may run.",
    "A check that runs longer is stopped and counts as not passed.",
    "Five minutes is the default.",
];

pub fn check_minutes(minutes: u64) -> String {
    format!("{minutes} min")
}

pub fn check_seconds(seconds: u64) -> String {
    format!("{seconds} s")
}

pub fn check_detail(command: &str, limit: &str) -> String {
    format!("{command}{DOT_SEPARATOR}{limit}")
}
