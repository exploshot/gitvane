mod about;
mod accounts;
mod agent_activity;
mod agent_changes;
mod agent_channels;
mod agent_cleanup;
mod agent_environment;
mod agent_runs;
mod agent_setup;
mod agent_surfaces;
mod ai_help;
mod app_update;
mod automatic_review;
mod bisect;
mod branch_review;
mod ci_runs;
mod code_notes;
mod companion;
mod consent;
mod constellation;
mod context_menu;
mod dashboard;
mod data_folder;
mod dependencies_tab;
mod dependency_insights;
mod detail;
mod diff;
mod discard;
mod engine_metrics;
mod explain;
mod feedback;
mod flow_names;
mod flows;
mod footer;
mod forge_clone;
mod format;
mod history_purge;
mod insights;
mod issues;
mod jobs;
mod local_checks;
mod local_review;
mod managed;
mod management;
mod messages;
mod model_providers;
mod multiplan;
mod new_pull_request;
mod operations;
mod profile_writer;
mod provider_review;
mod pull_request_actions;
mod pull_request_preview;
mod pull_requests;
mod release;
mod repository;
mod repository_commands;
mod repository_pull_requests;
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
mod split_changes;
mod stack;
mod switch;
mod system_notifications;
mod terminal;
mod text;
mod undo;
mod working_tree;
mod worktrees_modal;

mod generated {
    include!(concat!(env!("OUT_DIR"), "/texts.rs"));
}

use shared_types::remote_connect::{RemoteLossCause, RemoteLossLimit, RemoteLossSide};

pub use about::*;
pub use accounts::*;
pub use agent_activity::*;
pub use agent_changes::*;
pub use agent_channels::*;
pub use agent_cleanup::*;
pub use agent_environment::*;
pub use agent_runs::*;
pub use agent_setup::*;
pub use agent_surfaces::*;
pub use ai_help::*;
pub use app_update::*;
pub use automatic_review::*;
pub use bisect::*;
pub use branch_review::*;
pub use ci_runs::*;
pub use code_notes::*;
pub use companion::*;
pub use consent::*;
pub use constellation::*;
pub use context_menu::*;
pub use dashboard::*;
pub use data_folder::*;
pub use dependencies_tab::*;
pub use dependency_insights::*;
pub use detail::*;
pub use diff::*;
pub use discard::*;
pub use engine_metrics::*;
pub use explain::*;
pub use feedback::*;
pub use flow_names::*;
pub use flows::*;
pub use footer::*;
pub use forge_clone::*;
pub use format::*;
pub use generated::*;
pub use history_purge::*;
pub use insights::*;
pub use issues::*;
pub use jobs::*;
pub use local_checks::*;
pub use local_review::*;
pub use managed::*;
pub use management::*;
pub use messages::*;
pub use model_providers::*;
pub use multiplan::*;
pub use new_pull_request::*;
pub use operations::*;
pub use profile_writer::*;
pub use provider_review::*;
pub use pull_request_actions::*;
pub use pull_request_preview::*;
pub use pull_requests::*;
pub use release::*;
pub use repository::*;
pub use repository_commands::*;
pub use repository_pull_requests::*;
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
pub use split_changes::*;
pub use stack::*;
pub use switch::*;
pub use system_notifications::*;
pub use terminal::*;
pub use text::*;
pub use texts::errors::*;
pub use undo::*;
pub use working_tree::*;
pub use worktrees_modal::*;

pub const WINDOW_TITLE: &str = "GitVane";
pub fn remote_loss_detail(cause: &RemoteLossCause) -> String {
    let side = match cause.side {
        RemoteLossSide::TunnelSsh => REMOTE_LOSS_SIDE_TUNNEL.as_str(),
        RemoteLossSide::LauncherSsh => REMOTE_LOSS_SIDE_LAUNCHER.as_str(),
        RemoteLossSide::Daemon => REMOTE_LOSS_SIDE_DAEMON.as_str(),
        RemoteLossSide::WebSocket => REMOTE_LOSS_SIDE_SOCKET.as_str(),
    };
    let limit = cause.limit.map(|limit| match limit {
        RemoteLossLimit::PongTimeout => REMOTE_LOSS_LIMIT_PONG.as_str(),
        RemoteLossLimit::InvalidationSize => REMOTE_LOSS_LIMIT_NOTICE.as_str(),
        RemoteLossLimit::FrameSize => REMOTE_LOSS_LIMIT_FRAME.as_str(),
        RemoteLossLimit::QueueOverflow => REMOTE_LOSS_LIMIT_QUEUE.as_str(),
        RemoteLossLimit::PeerClosed => REMOTE_LOSS_LIMIT_PEER.as_str(),
    });
    let mut lines = vec![side.to_owned()];
    lines.extend(limit.map(str::to_owned));
    lines.extend(cause.exit_code.map(remote_loss_exit));
    let tails = [&cause.tunnel_stderr, &cause.launcher_stderr];
    lines.extend(tails.into_iter().flatten().map(|tail| tail.text.trim().to_owned()));
    lines.retain(|line| !line.is_empty());
    lines.join("\n")
}
