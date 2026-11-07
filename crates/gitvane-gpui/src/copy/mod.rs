mod attention;
mod messages;
mod rows;
mod summary;

pub use attention::*;
pub use messages::*;
pub use rows::*;
pub use summary::*;

pub const WINDOW_TITLE: &str = "GitVane";
pub const WORKSPACE_TITLE: &str = "Workspace";
pub const TAB_DASHBOARD: &str = "Dashboard";
pub const OPEN_REPOSITORY: &str = "Open repository";
pub const REFRESH: &str = "Refresh";
pub const REFRESHING: &str = "Refreshing…";
pub const PICKER_PROMPT: &str = "Open repository";
