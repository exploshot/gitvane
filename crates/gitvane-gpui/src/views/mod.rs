mod app_shell;
mod dashboard;
mod repository;
mod status_footer;

pub use app_shell::AppShell;
pub use dashboard::{
    ConsentDialog, ConsentOutcome, DashboardEvent, DashboardView, PullRequestPanel,
};
pub use repository::{RepositoryEvent, RepositoryView};
pub use status_footer::StatusFooter;
