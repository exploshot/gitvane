mod attention;
mod consent;
mod footer;
mod messages;
mod pull_requests;
mod rows;
mod summary;

pub use attention::*;
pub use consent::*;
pub use footer::*;
pub use messages::*;
pub use pull_requests::*;
pub use rows::*;
pub use summary::*;

pub const WINDOW_TITLE: &str = "GitVane";
pub const WORKSPACE_TITLE: &str = "Workspace";
pub const TAB_DASHBOARD: &str = "Dashboard";
pub const OPEN_REPOSITORY: &str = "Open repository";
pub const REFRESH: &str = "Refresh";
pub const REFRESHING: &str = "Refreshing…";
pub const PICKER_PROMPT: &str = "Open repository";
