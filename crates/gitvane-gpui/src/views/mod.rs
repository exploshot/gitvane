mod app_shell;
mod dashboard;

pub use app_shell::AppShell;
pub use dashboard::{
    DASHBOARD_ROWS_SELECTOR, DashboardView, OPEN_REPOSITORY_ACTION_SELECTOR,
    REFRESH_ACTION_SELECTOR,
};
