mod agents;
mod app_shell;
mod app_update;
mod blame_host;
mod check_log_pane;
mod ci_insights;
mod conversation;
mod dashboard;
mod data_folder_notice;
mod diff_images;
mod external_browser;
mod feedback;
mod fit_host;
mod forge_clone;
mod grants;
mod hover_card;
mod pane_persistence;
mod pull_request_commands;
pub(crate) mod pull_request_preview;
pub(crate) mod pull_request_text;
mod pull_requests;
mod repository;
mod review;
mod scoped_view;
mod secret_save;
mod settings;
mod sign_in_window;
mod spaces;
mod status_footer;
mod terminal;
mod update_recovery;

use std::rc::Rc;

use gpui::{App, Context, Entity};

use crate::atoms::ActionHandler;

pub use agents::{
    AgentAttachedTerminalOpened, AgentChangesRequested, AgentSetupSettingsRequested,
    AgentTerminalRequested, AgentTicketRequested, AgentWorktreeRequested, AgentsView,
    ModelSignInRequested, ReleaseFollowUp, RunStoppedAtLimit,
};
pub use app_shell::AppShell;
pub use app_update::{AppUpdates, report_install_outcome};
pub(crate) use app_update::{pending_install_work, withdraw_install};
pub(crate) use blame_host::report_inspection;
pub use blame_host::{BlameCardParts, BlameHost};
pub use ci_insights::{
    apply_log_reveal, copy_log_to_clipboard, load_when_settled, spawn_ci_insights, toggle_log_wrap,
};
pub use conversation::spawn_conversation;
pub use dashboard::{ConsentDialog, ConsentOutcome, DashboardEvent, DashboardView};
pub use data_folder_notice::DataFolderNotice;
pub use external_browser::open_external;
pub use feedback::FeedbackView;
pub use forge_clone::{ForgeCloneEvent, ForgeCloneView};
pub(crate) use hover_card::{
    CardOpened, dependency_card_host, dependency_token_hover, drive_hover_card,
    drive_scoped_hover_card, spawn_token_releases,
};
pub use pull_request_commands::{
    pull_request_command_work, spawn_merge_options, spawn_pull_request_command,
    spawn_reviewer_search, spawn_sent_drafts,
};
pub use pull_requests::{
    AccountsRestored, AccountsSettingsRequested, ChecksRequested, IssueRequested,
    LocalPullRequestRequested, MultiplanReviewRequested, OfflineStateChanged, PlanStackRequested,
    PullRequestPanel, PullRequestsSynced, RepositoryActionRequested, ReviewRequested,
};
pub use repository::{PushedRef, RepositoryEvent, RepositoryHeader, RepositoryView};
pub use review::{ReviewEvent, ReviewView};
pub use settings::{
    AgentSetupRequested, AiHelpSettingsChanged, ForgeWizardRequested, ProviderAccountsChanged,
    SettingsApplied, SettingsClosed, SettingsRepairAsked, SettingsView,
};
pub use sign_in_window::SignInWindow;
pub use spaces::{SpaceSettingsRequested, SpacesView};
pub(crate) use status_footer::any_window_visible;
pub use status_footer::{StatusFooter, TerminalFooterSummary};
pub use terminal::{TerminalPasteRequest, TerminalView, TerminalViewEvent};
pub use update_recovery::{AlreadyRunning, RecoveryOffer, UpdateRecovery};

fn stage_width(window: &gpui::Window) -> f32 {
    f32::from(window.viewport_size().width) - crate::theme::STAGE_CHROME_PX
}

pub(crate) fn bind<V: 'static, A: 'static>(
    entity: &Entity<V>,
    run: fn(&mut V, A, &mut Context<V>),
) -> ActionHandler<A> {
    let entity = entity.clone();
    Rc::new(move |action, cx: &mut App| entity.update(cx, |view, cx| run(view, action, cx)))
}
