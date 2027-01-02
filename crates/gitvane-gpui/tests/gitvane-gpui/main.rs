#[path = "../account_watch.rs"]
mod account_watch;
#[path = "../agent_activity.rs"]
mod agent_activity;
#[path = "../agent_marks.rs"]
mod agent_marks;
#[path = "../agent_run_history.rs"]
mod agent_run_history;
#[path = "../agent_runs_host_running.rs"]
mod agent_runs_host_running;
#[path = "../agent_start_question.rs"]
mod agent_start_question;
#[path = "../agent_threads.rs"]
mod agent_threads;
#[path = "../agents_all_repositories.rs"]
mod agents_all_repositories;
#[path = "../ai_help.rs"]
mod ai_help;
#[path = "../ai_help_form.rs"]
mod ai_help_form;
#[path = "../amend_note_fetch.rs"]
mod amend_note_fetch;
#[path = "../automatic_review_model.rs"]
mod automatic_review_model;
#[path = "../bisect.rs"]
mod bisect;
#[path = "../blame_picture.rs"]
mod blame_picture;
#[path = "../check_log_steps.rs"]
mod check_log_steps;
#[path = "../ci_runs.rs"]
mod ci_runs;
#[path = "../ci_status_icon.rs"]
mod ci_status_icon;
#[path = "../click_support/mod.rs"]
mod click_support;
#[path = "../code_notes_model.rs"]
mod code_notes_model;
#[path = "../command_line_row.rs"]
mod command_line_row;
#[path = "../command_palette.rs"]
mod command_palette;
#[path = "../commit_composer_layout.rs"]
mod commit_composer_layout;
#[path = "../commit_detail.rs"]
mod commit_detail;
#[path = "../commit_graph.rs"]
mod commit_graph;
#[path = "../commit_range_keys.rs"]
mod commit_range_keys;
#[path = "../commit_suggestion.rs"]
mod commit_suggestion;
#[path = "../compare_files_window.rs"]
mod compare_files_window;
#[path = "../conflicts_resolution.rs"]
mod conflicts_resolution;
#[path = "../constellation_model.rs"]
mod constellation_model;
#[path = "../context_menu.rs"]
mod context_menu;
#[path = "../core_flow_smoke.rs"]
mod core_flow_smoke;
#[path = "../dashboard_flow.rs"]
mod dashboard_flow;
#[path = "../data_folder_notice.rs"]
mod data_folder_notice;
#[path = "../dependency_insights.rs"]
mod dependency_insights;
#[path = "../diff_context.rs"]
mod diff_context;
#[path = "../diff_hunk_step.rs"]
mod diff_hunk_step;
#[path = "../diff_presentation.rs"]
mod diff_presentation;
#[path = "../diff_reload_keeps_view.rs"]
mod diff_reload_keeps_view;
#[path = "../diff_scope.rs"]
mod diff_scope;
#[path = "../diff_support/mod.rs"]
mod diff_support;
#[path = "../diff_viewer.rs"]
mod diff_viewer;
#[path = "../discard.rs"]
mod discard;
#[path = "../dropdown_keys.rs"]
mod dropdown_keys;
#[path = "../excalidraw.rs"]
mod excalidraw;
#[path = "../explain.rs"]
mod explain;
#[path = "../external_browser.rs"]
mod external_browser;
#[path = "../file_inspection.rs"]
mod file_inspection;
#[path = "../file_view_fills_pane.rs"]
mod file_view_fills_pane;
#[path = "../flow_editing.rs"]
mod flow_editing;
#[path = "../flow_runs.rs"]
mod flow_runs;
#[path = "../forge_listing.rs"]
mod forge_listing;
#[path = "../git_fixture/mod.rs"]
mod git_fixture;
#[path = "../give_to_agent.rs"]
mod give_to_agent;
#[path = "../graph_seed_filter.rs"]
mod graph_seed_filter;
#[path = "../history_purge_runtime.rs"]
mod history_purge_runtime;
#[path = "../history_purge_scroll.rs"]
mod history_purge_scroll;
#[path = "../history_scroll_scope.rs"]
mod history_scroll_scope;
#[path = "../hovercard_pointer.rs"]
mod hovercard_pointer;
#[path = "../idle_support/mod.rs"]
mod idle_support;
#[path = "../index_ready.rs"]
mod index_ready;
#[path = "../index_wake.rs"]
mod index_wake;
#[path = "../info_hint.rs"]
mod info_hint;
#[path = "../issue_detail_navigation.rs"]
mod issue_detail_navigation;
#[path = "../issue_intake.rs"]
mod issue_intake;
#[path = "../issue_text.rs"]
mod issue_text;
#[path = "../jujutsu_repository.rs"]
mod jujutsu_repository;
#[path = "../keyboard_reach.rs"]
mod keyboard_reach;
#[path = "../lfs_download_attribution.rs"]
mod lfs_download_attribution;
#[path = "../local_review_send_model.rs"]
mod local_review_send_model;
#[path = "../lore_repository.rs"]
mod lore_repository;
#[path = "../lru.rs"]
mod lru;
#[path = "../managed_settings.rs"]
mod managed_settings;
#[path = "../management.rs"]
mod management;
#[path = "../../../workspace-runtime/tests/common/memory_key_vault.rs"]
mod memory_key_vault;
#[path = "../mermaid_layout.rs"]
mod mermaid_layout;
#[path = "../mermaid_segments.rs"]
mod mermaid_segments;
#[path = "../mermaid_state.rs"]
mod mermaid_state;
#[path = "../mermaid_subgraph.rs"]
mod mermaid_subgraph;
#[path = "../messages_tracing.rs"]
mod messages_tracing;
#[path = "../model_login_rows.rs"]
mod model_login_rows;
#[path = "../multiplan_scene.rs"]
mod multiplan_scene;
#[path = "../../../cli/tests/network_startup.rs"]
mod network_startup;
#[path = "../pr_commits_model.rs"]
mod pr_commits_model;
const NETWORK_STARTUP_BINARY: &str = env!("CARGO_BIN_EXE_gitvane-gpui");
#[path = "../copy_notice.rs"]
mod copy_notice;
#[path = "../new_pull_request_scroll.rs"]
mod new_pull_request_scroll;
#[path = "../operations.rs"]
mod operations;
#[path = "../paste_wrap.rs"]
mod paste_wrap;
#[path = "../preview_page.rs"]
mod preview_page;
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
#[path = "../pull_request_start_stack.rs"]
mod pull_request_start_stack;
#[path = "../pull_request_support/mod.rs"]
mod pull_request_support;
#[path = "../queue_check_items.rs"]
mod queue_check_items;
#[path = "../quit_drain.rs"]
mod quit_drain;
#[path = "../ref_panel_keys.rs"]
mod ref_panel_keys;
#[path = "../ref_reveal.rs"]
mod ref_reveal;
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
#[path = "../repository_settings_scroll.rs"]
mod repository_settings_scroll;
#[path = "../review_blame.rs"]
mod review_blame;
#[path = "../review_drafts_model.rs"]
mod review_drafts_model;
#[path = "../review_local_comparison.rs"]
mod review_local_comparison;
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
#[path = "../settings_navigation_scroll.rs"]
mod settings_navigation_scroll;
#[path = "../settings_numbers.rs"]
mod settings_numbers;
#[path = "../settings_view.rs"]
mod settings_view;
#[path = "../shell_support/mod.rs"]
mod shell_support;
#[path = "../shortcuts.rs"]
mod shortcuts;
#[path = "../sound.rs"]
mod sound;
#[path = "../source_open_split.rs"]
mod source_open_split;
#[path = "../space_dialog.rs"]
mod space_dialog;
#[path = "../split_model.rs"]
mod split_model;
#[path = "../stack_agent_gating.rs"]
mod stack_agent_gating;
#[path = "../stack_land_view.rs"]
mod stack_land_view;
#[path = "../stack_order.rs"]
mod stack_order;
#[path = "../stack_panel.rs"]
mod stack_panel;
#[path = "../stash_preview.rs"]
mod stash_preview;
#[path = "../support/mod.rs"]
mod support;
#[path = "../switch_dialog.rs"]
mod switch_dialog;
#[path = "../system_notification_text.rs"]
mod system_notification_text;
#[path = "../tab_model.rs"]
mod tab_model;
#[path = "../terminal_canvas.rs"]
mod terminal_canvas;
#[path = "../terminal_colors.rs"]
mod terminal_colors;
#[path = "../terminal_multiline_paste_setting.rs"]
mod terminal_multiline_paste_setting;
#[path = "../terminal_panel.rs"]
mod terminal_panel;
#[path = "../terminal_tabs.rs"]
mod terminal_tabs;
#[path = "../triage_l3715.rs"]
mod triage_l3715;
#[path = "../uasset_preview.rs"]
mod uasset_preview;
#[path = "../wait_support/mod.rs"]
mod wait_support;
#[path = "../watch_refresh.rs"]
mod watch_refresh;
#[path = "../window_placement.rs"]
mod window_placement;
#[path = "../working_tree.rs"]
mod working_tree;
#[path = "../worktree_health.rs"]
mod worktree_health;
#[path = "../worktree_inspection.rs"]
mod worktree_inspection;
#[path = "../worktree_overlap.rs"]
mod worktree_overlap;
#[path = "../written_markdown.rs"]
mod written_markdown;
#[cfg(target_os = "linux")]
#[path = "../zbus_header.rs"]
mod zbus_header;

#[path = "../status_bar.rs"]
mod status_bar;
