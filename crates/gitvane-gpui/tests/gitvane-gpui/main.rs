#[path = "../account_change_pull_requests.rs"]
mod account_change_pull_requests;
#[path = "../account_change_sync.rs"]
mod account_change_sync;
#[path = "../account_watch.rs"]
mod account_watch;
#[path = "../agent_run_history.rs"]
mod agent_run_history;
#[path = "../appearance_palette.rs"]
mod appearance_palette;
#[path = "../blame_picture.rs"]
mod blame_picture;
#[path = "../changed_files.rs"]
mod changed_files;
#[path = "../ci_insights.rs"]
mod ci_insights;
#[path = "../ci_status_icon.rs"]
mod ci_status_icon;
#[path = "../click_support/mod.rs"]
mod click_support;
#[path = "../command_palette.rs"]
mod command_palette;
#[path = "../commit_detail.rs"]
mod commit_detail;
#[path = "../commit_graph.rs"]
mod commit_graph;
#[path = "../commit_trailer_breaks.rs"]
mod commit_trailer_breaks;
#[path = "../compare_files_window.rs"]
mod compare_files_window;
#[path = "../constellation_model.rs"]
mod constellation_model;
#[path = "../context_menu.rs"]
mod context_menu;
#[path = "../core_flow_smoke.rs"]
mod core_flow_smoke;
#[path = "../dashboard_flow.rs"]
mod dashboard_flow;
#[path = "../dependency_insights.rs"]
mod dependency_insights;
#[path = "../diff_close.rs"]
mod diff_close;
#[path = "../diff_context.rs"]
mod diff_context;
#[path = "../diff_hunk_step.rs"]
mod diff_hunk_step;
#[path = "../diff_pane_expansion.rs"]
mod diff_pane_expansion;
#[path = "../diff_presentation.rs"]
mod diff_presentation;
#[path = "../diff_reload_keeps_view.rs"]
mod diff_reload_keeps_view;
#[path = "../diff_scope.rs"]
mod diff_scope;
#[path = "../diff_viewer.rs"]
mod diff_viewer;
#[path = "../external_browser.rs"]
mod external_browser;
#[path = "../file_inspection.rs"]
mod file_inspection;
#[path = "../flow_editing.rs"]
mod flow_editing;
#[path = "../flow_runs.rs"]
mod flow_runs;
#[path = "../footer_parity.rs"]
mod footer_parity;
#[path = "../forge_listing.rs"]
mod forge_listing;
#[path = "../git_fixture/mod.rs"]
mod git_fixture;
#[path = "../graph_insights.rs"]
mod graph_insights;
#[path = "../graph_seed_filter.rs"]
mod graph_seed_filter;
#[path = "../history_job.rs"]
mod history_job;
#[path = "../history_load_work.rs"]
mod history_load_work;
#[path = "../history_scroll_scope.rs"]
mod history_scroll_scope;
#[path = "../hovercard_footer.rs"]
mod hovercard_footer;
#[path = "../icons.rs"]
mod icons;
#[path = "../idle_support/mod.rs"]
mod idle_support;
#[path = "../index_ready.rs"]
mod index_ready;
#[path = "../index_wake.rs"]
mod index_wake;
#[path = "../insights_view.rs"]
mod insights_view;
#[path = "../issue_intake.rs"]
mod issue_intake;
#[path = "../issue_open.rs"]
mod issue_open;
#[path = "../issue_pill.rs"]
mod issue_pill;
#[path = "../issue_text.rs"]
mod issue_text;
#[path = "../lru.rs"]
mod lru;
#[path = "../managed_settings.rs"]
mod managed_settings;
#[path = "../management.rs"]
mod management;
#[path = "../mermaid_git67.rs"]
mod mermaid_git67;
#[path = "../mermaid_layout.rs"]
mod mermaid_layout;
#[path = "../mermaid_segments.rs"]
mod mermaid_segments;
#[path = "../mermaid_state.rs"]
mod mermaid_state;
#[path = "../mermaid_viewer.rs"]
mod mermaid_viewer;
#[path = "../messages_tracing.rs"]
mod messages_tracing;
#[path = "../multiplan_scene.rs"]
mod multiplan_scene;
#[path = "../../../cli/tests/network_startup.rs"]
mod network_startup;
const NETWORK_STARTUP_BINARY: &str = env!("CARGO_BIN_EXE_gitvane-gpui");
#[path = "../no_inline_banners.rs"]
mod no_inline_banners;
#[path = "../open_dispatch_once.rs"]
mod open_dispatch_once;
#[path = "../operations.rs"]
mod operations;
#[path = "../provider_card.rs"]
mod provider_card;
#[path = "../pull_request_card.rs"]
mod pull_request_card;
#[path = "../pull_request_comment_composer.rs"]
mod pull_request_comment_composer;
#[path = "../pull_request_labels.rs"]
mod pull_request_labels;
#[path = "../pull_request_poll_backoff.rs"]
mod pull_request_poll_backoff;
#[path = "../pull_request_support/mod.rs"]
mod pull_request_support;
#[path = "../queue_check_items.rs"]
mod queue_check_items;
#[path = "../quit_drain.rs"]
mod quit_drain;
#[path = "../recent_display.rs"]
mod recent_display;
#[path = "../ref_reveal.rs"]
mod ref_reveal;
#[path = "../ref_row.rs"]
mod ref_row;
#[path = "../remote_worker_panel.rs"]
mod remote_worker_panel;
#[path = "../remote_worker_view.rs"]
mod remote_worker_view;
#[path = "../remote_workers.rs"]
mod remote_workers;
#[path = "../repository_commands.rs"]
mod repository_commands;
#[path = "../repository_insights.rs"]
mod repository_insights;
#[path = "../repository_model.rs"]
mod repository_model;
#[path = "../repository_mount/mod.rs"]
mod repository_mount;
#[path = "../repository_offline_ready.rs"]
mod repository_offline_ready;
#[path = "../repository_pull_requests.rs"]
mod repository_pull_requests;
#[path = "../repository_settings.rs"]
mod repository_settings;
#[path = "../review_blame.rs"]
mod review_blame;
#[path = "../review_drafts_model.rs"]
mod review_drafts_model;
#[path = "../review_mark_unavailable.rs"]
mod review_mark_unavailable;
#[path = "../review_panes.rs"]
mod review_panes;
#[path = "../review_sidebar_row.rs"]
mod review_sidebar_row;
#[path = "../review_submit_outbox.rs"]
mod review_submit_outbox;
#[path = "../review_sync_failure.rs"]
mod review_sync_failure;
#[path = "../review_thread_column.rs"]
mod review_thread_column;
#[path = "../review_verdict_before_status.rs"]
mod review_verdict_before_status;
#[path = "../reviewer_suggestions.rs"]
mod reviewer_suggestions;
#[path = "../routine_jobs.rs"]
mod routine_jobs;
#[path = "../scrollable.rs"]
mod scrollable;
#[path = "../selection_check.rs"]
mod selection_check;
#[path = "../settings_editors.rs"]
mod settings_editors;
#[path = "../settings_numbers.rs"]
mod settings_numbers;
#[path = "../settings_view.rs"]
mod settings_view;
#[path = "../shell_support/mod.rs"]
mod shell_support;
#[path = "../shortcuts.rs"]
mod shortcuts;
#[path = "../source_open_split.rs"]
mod source_open_split;
#[path = "../splitter_paint.rs"]
mod splitter_paint;
#[path = "../stack_agent_gating.rs"]
mod stack_agent_gating;
#[path = "../stack_panel.rs"]
mod stack_panel;
#[path = "../stack_pull_request_hovercard.rs"]
mod stack_pull_request_hovercard;
#[path = "../stash_preview.rs"]
mod stash_preview;
#[path = "../status_footer.rs"]
mod status_footer;
#[path = "../subview_population/mod.rs"]
mod subview_population;
#[path = "../support/mod.rs"]
mod support;
#[path = "../surface_exclusivity.rs"]
mod surface_exclusivity;
#[path = "../tab_drag.rs"]
mod tab_drag;
#[path = "../tab_model.rs"]
mod tab_model;
#[path = "../times.rs"]
mod times;
#[path = "../triage_l3715.rs"]
mod triage_l3715;
#[path = "../wait_support/mod.rs"]
mod wait_support;
#[path = "../watch_refresh.rs"]
mod watch_refresh;
#[path = "../window_placement.rs"]
mod window_placement;
#[path = "../working_tree.rs"]
mod working_tree;
#[path = "../worktree_description.rs"]
mod worktree_description;
#[path = "../worktree_health.rs"]
mod worktree_health;
#[path = "../worktree_health_mounted.rs"]
mod worktree_health_mounted;
#[path = "../worktree_inspection.rs"]
mod worktree_inspection;
#[path = "../worktree_wip_graph.rs"]
mod worktree_wip_graph;
