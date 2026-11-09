mod attention;
mod consent;
mod diff;
mod footer;
mod jobs;
mod messages;
mod profile_writer;
mod pull_requests;
mod repository;
mod rows;
mod shortcuts;
mod summary;

pub use attention::*;
pub use consent::*;
pub use diff::*;
pub use footer::*;
pub use jobs::*;
pub use messages::*;
pub use profile_writer::*;
pub use pull_requests::*;
pub use repository::*;
pub use rows::*;
pub use shortcuts::*;
pub use summary::*;

pub const WINDOW_TITLE: &str = "GitVane";
pub const WINDOW_BOUNDS_SAVE_FAILED: &str = "Could not save the window position";
pub const LEGACY_STATE_DISCARDED: &str = "Records from an earlier profile were discarded";
pub const LEGACY_STATE_NOTICE_FAILED: &str =
    "Could not check for discarded earlier profile records";
pub const WINDOW_BOUNDS_RESTORE_FAILED: &str = "Could not restore the window position";
pub const WORKSPACE_TITLE: &str = "Workspace";
pub const TAB_DASHBOARD: &str = "Dashboard";
pub const OPEN_REPOSITORY: &str = "Open repository";
pub const REFRESH: &str = "Refresh";
pub const REFRESHING: &str = "Refreshing…";
pub const PICKER_PROMPT: &str = "Open repository";
