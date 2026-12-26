mod accounts;
mod agent_channels;
mod agent_environment;
mod agent_runs;
mod agent_setup;
mod agent_surfaces;
mod agent_task;
mod ai_help;
mod app_update;
mod automatic_review;
mod bisect;
mod branch_review;
mod ci_runs;
mod code_notes;
mod commit_card;
mod commit_suggestion;
mod companion;
mod consent;
mod constellation;
mod context_menu;
mod coupling;
mod dashboard;
mod dependencies_tab;
mod dependency_insights;
mod detail;
mod diff;
mod discard;
mod engine_metrics;
mod explain;
mod feedback;
mod flows;
mod footer;
mod forge_clone;
mod history_purge;
mod history_reorder;
mod insights;
mod issues;
mod jobs;
mod local_review;
mod managed;
mod management;
mod messages;
mod model_providers;
mod multiplan;
mod new_pull_request;
mod operations;
mod outbox_conflicts;
mod ownership_gaps;
mod profile_writer;
mod provider_review;
mod pull_request_actions;
mod pull_request_preview;
mod pull_requests;
mod release;
mod remote_workers;
mod repository;
mod repository_commands;
mod repository_pull_requests;
mod repository_settings;
mod review_drafts;
mod review_side_pane;
mod revision_browser;
mod rows;
mod secrets;
mod settings;
mod shortcuts;
mod source_dialog;
mod source_edit;
mod spaces;
mod stack;
mod switch;
mod system_notifications;
mod terminal;
mod text;
mod undo;
mod working_tree;
mod worktrees_modal;

use shared_types::remote_connect::{
    ReconnectRefusal, RemoteLossCause, RemoteLossLimit, RemoteLossSide,
};

pub use accounts::*;
pub use agent_channels::*;
pub use agent_environment::*;
pub use agent_runs::*;
pub use agent_setup::*;
pub use agent_surfaces::*;
pub use agent_task::*;
pub use ai_help::*;
pub use app_update::*;
pub use automatic_review::*;
pub use bisect::*;
pub use branch_review::*;
pub use ci_runs::*;
pub use code_notes::*;
pub use commit_card::*;
pub use commit_suggestion::*;
pub use companion::*;
pub use consent::*;
pub use constellation::*;
pub use context_menu::*;
pub use coupling::*;
pub use dashboard::*;
pub use dependencies_tab::*;
pub use dependency_insights::*;
pub use detail::*;
pub use diff::*;
pub use discard::*;
pub use engine_metrics::*;
pub use explain::*;
pub use feedback::*;
pub use flows::*;
pub use footer::*;
pub use forge_clone::*;
pub use history_purge::*;
pub use history_reorder::*;
pub use insights::*;
pub use issues::*;
pub use jobs::*;
pub use local_review::*;
pub use managed::*;
pub use management::*;
pub use messages::*;
pub use model_providers::*;
pub use multiplan::*;
pub use new_pull_request::*;
pub use operations::*;
pub use outbox_conflicts::*;
pub use ownership_gaps::*;
pub use profile_writer::*;
pub use provider_review::*;
pub use pull_request_actions::*;
pub use pull_request_preview::*;
pub use pull_requests::*;
pub use release::*;
pub use remote_workers::*;
pub use repository::*;
pub use repository_commands::*;
pub use repository_pull_requests::*;
pub use repository_settings::*;
pub use review_drafts::*;
pub use review_side_pane::*;
pub use revision_browser::*;
pub use rows::*;
pub use secrets::*;
pub use settings::*;
pub use shortcuts::*;
pub use source_dialog::*;
pub use source_edit::*;
pub use spaces::*;
pub use stack::*;
pub use switch::*;
pub use system_notifications::*;
pub use terminal::*;
pub use text::*;
pub use undo::*;
pub use working_tree::*;
pub use worktrees_modal::*;

pub const WINDOW_TITLE: &str = "GitVane";
pub const PR_PANES_RESTORE_FAILED: &str = "Could not restore the pull request pane widths";
pub const PR_PANES_SAVE_FAILED: &str = "Could not save the pull request pane widths";
pub const REVIEW_PANES_RESTORE_FAILED: &str = "Could not restore the review pane widths";
pub const REVIEW_PANES_SAVE_FAILED: &str = "Could not save the review pane widths";
pub const WINDOW_BOUNDS_SAVE_FAILED: &str = "Could not save the window position";
pub const LEGACY_STATE_DISCARDED: &str = "Records from an earlier profile were discarded";
pub const LEGACY_STATE_NOTICE_FAILED: &str =
    "Could not check for discarded earlier profile records";
pub const DESCRIPTOR_LIMIT_RAISE_FAILED: &str = "Could not raise the open file limit";
pub const CACHE_ENGINE_UNAVAILABLE: &str = "Dependency cache unavailable; continuing without it";
pub const ISSUE_CACHE_RECONCILE_FAILED: &str =
    "Could not check cached issues against their connections";
pub const WINDOW_BOUNDS_RESTORE_FAILED: &str = "Could not restore the window position";
pub const TAB_DASHBOARD: &str = "Dashboard";
pub const OPEN_REPOSITORY: &str = "Open repository";
pub const NAV_BACK: &str = "Go back";
pub const NAV_FORWARD: &str = "Go forward";
pub const TAB_NEW: &str = "Open a repository in a new tab";
pub const TAB_MENU: &str = "Open workspace tabs";
pub const TAB_CLOSE_PREFIX: &str = "Close ";
pub const TAB_LOCAL: &str = "Local";

pub fn tab_agents_running(count: usize) -> String {
    format!("Agents running: {count}")
}
pub const TAB_REMOTE_FALLBACK_HOST: &str = "Remote host";
pub const TAB_HEALTH_CONNECTED: &str = "Connected";
pub const TAB_HEALTH_RECONNECTING: &str = "Reconnecting";
pub const TAB_HEALTH_DISCONNECTED: &str = "Disconnected";
pub const TAB_HEALTH_NOT_WATCHING: &str = "Not watching";
pub const REWATCH_REMOTE: &str = "Re-watch";
pub const JOB_REWATCHING_REMOTE: &str = "Restarting remote watcher";
pub const REMOTE_RUNTIME_UNAVAILABLE: &str =
    "No remote connection is available to restart the watcher";
pub const REMOTE_WATCH_STOPPED: &str = "Remote repository changes are no longer tracked";
pub const REMOTE_CONNECTION_LOST: &str = "Remote connection lost";
pub const REMOTE_RECONNECT: &str = "Reconnect";
pub fn reconnect_refused(refusal: ReconnectRefusal) -> &'static str {
    match refusal {
        ReconnectRefusal::HostKeyChanged => {
            "The host key changed. Check that this is the right computer, correct known_hosts, \
             then reconnect"
        }
        ReconnectRefusal::HostKeyUnverified => {
            "The host key could not be verified. Accept it with ssh in a terminal, then reconnect"
        }
        ReconnectRefusal::SignInRefused => {
            "Sign-in was refused. Unlock or add your SSH key, then reconnect"
        }
        ReconnectRefusal::Other => {
            "The connection could not be restored. Resolve the cause below, then reconnect"
        }
    }
}
pub fn remote_loss_detail(cause: &RemoteLossCause) -> String {
    let side = match cause.side {
        RemoteLossSide::TunnelSsh => "The SSH tunnel ended",
        RemoteLossSide::LauncherSsh => "The SSH session running the daemon ended",
        RemoteLossSide::Daemon => "The remote daemon ended",
        RemoteLossSide::WebSocket => "The connection to the remote daemon closed",
    };
    let limit = cause.limit.map(|limit| match limit {
        RemoteLossLimit::PongTimeout => "the daemon stopped answering",
        RemoteLossLimit::InvalidationSize => "a change notice was too large",
        RemoteLossLimit::FrameSize => "a message was too large",
        RemoteLossLimit::QueueOverflow => "too many messages were waiting",
        RemoteLossLimit::PeerClosed => "the other side closed the connection",
    });
    let mut lines = vec![side.to_owned()];
    lines.extend(limit.map(str::to_owned));
    lines.extend(cause.exit_code.map(|code| format!("exit code {code}")));
    let tails = [&cause.tunnel_stderr, &cause.launcher_stderr];
    lines.extend(tails.into_iter().flatten().map(|tail| tail.text.trim().to_owned()));
    lines.retain(|line| !line.is_empty());
    lines.join("\n")
}
pub const TAB_HOST_LOOKUP_FAILED: &str = "Could not resolve the remote host of an open tab";
pub const TAB_UNAVAILABLE: &str = "Unavailable";
pub const TAB_RESTORING: &str = "Restoring";
pub const TAB_UNAVAILABLE_BODY: &str = "This repository could not be opened.";
pub const WINDOW_MINIMIZE: &str = "Minimize window";
pub const WINDOW_MAXIMIZE: &str = "Maximize window";
pub const WINDOW_RESTORE: &str = "Restore window";
pub const WINDOW_CLOSE: &str = "Close window";
pub const SOURCE_OPEN: &str = "Open";
pub const REFRESH: &str = "Refresh";
pub const CANCEL: &str = "Cancel";
pub const ARROW: &str = "→";
pub const SPACED_ARROW: &str = " → ";

fn plural(count: impl std::fmt::Display, one: &str, many: &str) -> String {
    let count = count.to_string();
    format!("{count} {}", if count == "1" { one } else { many })
}
