pub mod agent_bus_commands;
pub mod agent_run_commands;
pub mod agent_tooling_commands;
pub mod branch_hygiene_commands;
pub mod branch_integration_commands;
pub mod conflict_agent_commands;
pub mod dependency_insights_commands;
pub mod desktop_workers;
pub mod error;
pub mod flow_commands;
pub mod graph_cache;
pub mod guest_layer_commands;
pub mod history_index;
pub mod ipc;
pub mod issue_tracker_commands;
#[cfg(target_os = "linux")]
pub mod linux_display;
pub mod local_agent_review_commands;
pub mod local_check_commands;
pub mod local_clone;
mod local_command_support;
pub mod local_merge_commands;
pub mod local_pull_request_commands;
pub mod local_review_thread_commands;
pub mod oauth_commands;
pub mod platform_commands;
pub mod preview_commands;
pub mod profile_writer_commands;
pub mod programme_commands;
pub mod provider_commands;
pub mod pull_request_commands;
pub mod pull_request_inbox_commands;
pub mod recent_repository_commands;
pub mod remote_connections;
pub mod remote_consent;
pub mod repository_insights_commands;
pub mod repository_provider_link_commands;
pub mod repository_watch;
pub mod retention_task;
pub mod review_analysis_commands;
pub mod review_draft_commands;
pub mod review_mark_commands;
pub mod review_repository;
pub mod saved_pr_view_commands;
pub mod shutdown;
pub mod stack_commands;
pub mod stack_submission;
pub mod unreachable_recents;
pub mod user_layer_commands;

use std::path::Path;

use specta::Language;

const CONSTANTS_START: &str = "/** user-defined constants **/\n\n";
const TYPES_START: &str = "\n\n/** user-defined types **/";

pub struct StableSpectaBuilder {
    inner: tauri_specta::Builder<tauri::Wry>,
}

impl StableSpectaBuilder {
    pub fn export_str(
        &self,
        config: specta_typescript::Typescript,
    ) -> Result<String, specta_typescript::ExportError> {
        self.render(&config)
    }

    fn render(
        &self,
        config: &specta_typescript::Typescript,
    ) -> Result<String, specta_typescript::ExportError> {
        let bindings = self.inner.export_str(config)?;
        let missing_section = || {
            specta_typescript::ExportError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "generated binding constants section is missing",
            ))
        };
        let (before, remainder) =
            bindings.split_once(CONSTANTS_START).ok_or_else(missing_section)?;
        let (constants, after) = remainder.split_once(TYPES_START).ok_or_else(missing_section)?;
        let mut lines: Vec<&str> = constants.lines().collect();
        lines.sort_unstable();
        Ok(format!("{before}{CONSTANTS_START}{}{TYPES_START}{after}", lines.join("\n")))
    }

    pub fn export(
        &self,
        config: specta_typescript::Typescript,
        path: impl AsRef<Path>,
    ) -> Result<(), specta_typescript::ExportError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bindings = self.render(&config)?;
        std::fs::write(path, bindings)?;
        config.format(path)?;
        Ok(())
    }

    pub fn invoke_handler(
        &self,
    ) -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static + use<> {
        self.inner.invoke_handler()
    }

    pub fn mount_events(&self, app: &impl tauri::Manager<tauri::Wry>) {
        self.inner.mount_events(app);
    }
}

#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
struct PrInboxBindingConstants {
    changed_event: &'static str,
    list_limit: u32,
}

#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
struct IssueTrackerBindingConstants {
    max_prefixes: usize,
}

pub fn specta_typescript_config() -> specta_typescript::Typescript {
    specta_typescript::Typescript::default().bigint(specta_typescript::BigIntExportBehavior::Number)
}

pub fn specta_builder() -> StableSpectaBuilder {
    let inner = tauri_specta::Builder::<tauri::Wry>::new()
        .commands(tauri_specta::collect_commands![
            platform_commands::get_host_platform,
            profile_writer_commands::get_profile_writer_state,
            guest_layer_commands::get_guest_layer_status,
            guest_layer_commands::fetch_guest_layer,
            guest_layer_commands::remove_guest_layer,
            guest_layer_commands::prune_guest_layers,
            flow_commands::list_flows,
            flow_commands::list_flow_executions,
            flow_commands::get_flow_execution,
            flow_commands::get_flow_execution_for_run,
            flow_commands::start_flow_execution,
            flow_commands::approve_flow_execution,
            flow_commands::reject_flow_execution,
            flow_commands::stop_flow_execution,
            flow_commands::get_flow,
            flow_commands::create_flow,
            flow_commands::duplicate_flow,
            flow_commands::archive_flow,
            flow_commands::restore_flow,
            flow_commands::save_flow_draft,
            flow_commands::save_flow_version,
            flow_commands::import_flow_yaml,
            flow_commands::export_flow_yaml,
            flow_commands::validate_flow,
            flow_commands::parse_flow_yaml,
            flow_commands::render_flow_yaml,
            flow_commands::simulate_flow,
            programme_commands::programme_list,
            programme_commands::programme_show,
            programme_commands::programme_approve,
            programme_commands::programme_queued_builds,
            programme_commands::programme_approval_states,
            programme_commands::programme_start_ready_build,
            programme_commands::programme_list_questions,
            programme_commands::programme_ask,
            programme_commands::programme_answer,
            programme_commands::programme_reopen,
            programme_commands::programme_resolve_suggestion,
            programme_commands::programme_set_agent_questions_enabled,
            programme_commands::programme_list_for_repository,
            programme_commands::programme_create,
            programme_commands::programme_create_from_stack,
            programme_commands::programme_nearby,
            programme_commands::programme_add_provider,
            programme_commands::programme_next,
            programme_commands::programme_mark_read,
            programme_commands::programme_window_get,
            programme_commands::programme_window_set,
            agent_bus_commands::send_bus_message,
            agent_bus_commands::get_gui_bus_principal,
            agent_bus_commands::get_bus_mailbox_mode,
            agent_bus_commands::get_agent_bus_mailboxes,
            agent_bus_commands::set_agent_bus_mailbox_mode,
            agent_bus_commands::list_agent_bus_held_deliveries,
            agent_bus_commands::release_agent_bus_held_delivery,
            agent_bus_commands::bridge_review_bus_comment,
            agent_bus_commands::list_bus_inbox,
            agent_bus_commands::read_bus_message,
            agent_bus_commands::acknowledge_bus_delivery,
            agent_bus_commands::set_bus_mailbox_mode,
            agent_bus_commands::release_held_bus_delivery,
            agent_bus_commands::subscribe_bus_changes,
            agent_bus_commands::unsubscribe_bus_changes,
            agent_run_commands::start_agent_run,
            agent_run_commands::get_agent_author_artifact,
            agent_run_commands::publish_agent_author,
            conflict_agent_commands::conflict_agent_available,
            conflict_agent_commands::get_conflict_agent_bundle,
            conflict_agent_commands::dispatch_conflict_agent,
            conflict_agent_commands::get_conflict_agent_proposal,
            conflict_agent_commands::get_conflict_agent_draft,
            conflict_agent_commands::discard_conflict_agent_proposal,
            conflict_agent_commands::accept_conflict_agent_proposal,
            agent_run_commands::get_agent_run,
            agent_run_commands::get_agent_run_detail,
            agent_run_commands::get_model_pool_observability,
            agent_run_commands::get_pool_history_retention,
            agent_run_commands::set_pool_history_retention,
            agent_run_commands::read_agent_artifact_chunk,
            agent_run_commands::get_model_provider_snapshot,
            agent_run_commands::get_agent_settings_status,
            agent_run_commands::set_local_task_launch_override,
            user_layer_commands::get_user_layer_status,
            user_layer_commands::build_user_layer,
            user_layer_commands::activate_user_layer,
            user_layer_commands::remove_user_layer,
            agent_run_commands::get_agent_environment_status,
            agent_run_commands::get_agent_egress_host_approval,
            agent_run_commands::approve_agent_egress_hosts,
            agent_run_commands::rebuild_agent_environment,
            agent_run_commands::prune_agent_environments,
            agent_run_commands::begin_model_provider_login,
            agent_run_commands::poll_model_provider_login,
            agent_run_commands::cancel_model_provider_login,
            agent_run_commands::add_model_provider_account,
            agent_run_commands::remove_model_provider_account,
            agent_run_commands::reorder_model_provider_accounts,
            agent_run_commands::set_model_provider_account_enabled,
            agent_run_commands::set_model_provider_account_concurrency,
            agent_run_commands::rename_model_provider_account,
            agent_run_commands::get_agent_session_description,
            agent_run_commands::list_agent_runs,
            agent_run_commands::get_agent_run_stats,
            agent_run_commands::get_agent_run_replay,
            agent_run_commands::list_agent_worktree_owners,
            agent_run_commands::cancel_agent_run,
            agent_run_commands::pause_agent_run,
            agent_run_commands::resume_agent_run,
            agent_run_commands::subscribe_agent_runs,
            agent_tooling_commands::preview_run_tool_grant,
            agent_tooling_commands::approve_run_tool_grant,
            agent_tooling_commands::list_run_tool_calls,
            agent_tooling_commands::set_mcp_server_activation,
            agent_tooling_commands::get_tooling_configuration_status,
            agent_tooling_commands::get_tool_approval_scope,
            agent_tooling_commands::set_tool_approval_scope,
            recent_repository_commands::load_recent_repositories,
            recent_repository_commands::replace_recent_repositories,
            issue_tracker_commands::list_issue_tracker_connections,
            issue_tracker_commands::connect_issue_tracker,
            issue_tracker_commands::connect_jira_issue_tracker,
            issue_tracker_commands::disconnect_issue_tracker,
            issue_tracker_commands::get_issue_tracker_bindings,
            issue_tracker_commands::put_issue_tracker_binding,
            issue_tracker_commands::remove_issue_tracker_binding,
            issue_tracker_commands::get_issue_tracker_preview,
            issue_tracker_commands::get_cancellable_issue_tracker_preview,
            issue_tracker_commands::warm_issue_tracker_previews,
            issue_tracker_commands::cancel_issue_tracker_preview,
            issue_tracker_commands::list_assigned_issue_tracker_issues,
            issue_tracker_commands::list_open_issue_tracker_issues,
            issue_tracker_commands::get_issue_tracker_asset,
            issue_tracker_commands::open_issue_tracker_issue,
            issue_tracker_commands::get_jira_transitions,
            issue_tracker_commands::transition_jira_issue,
            issue_tracker_commands::comment_on_jira_issue,
            issue_tracker_commands::link_jira_pull_request,
            provider_commands::connect_provider,
            provider_commands::list_provider_accounts,
            provider_commands::retry_credential_store,
            provider_commands::disconnect_provider,
            provider_commands::map_provider_repository,
            provider_commands::map_linked_provider_repository,
            provider_commands::list_provider_issues,
            provider_commands::get_provider_issue,
            provider_commands::get_provider_reference,
            provider_commands::open_provider_issue_in_browser,
            provider_commands::get_provider_review,
            provider_commands::get_ci_insights,
            provider_commands::load_provider_review_page,
            provider_commands::submit_provider_review,
            provider_commands::get_provider_job_log,
            pull_request_commands::sync_pull_requests,
            pull_request_commands::get_review_precompute_progress,
            pull_request_commands::list_cached_pull_requests,
            repository_insights_commands::get_repository_pr_insights,
            pull_request_inbox_commands::sweep_pull_request_inbox,
            pull_request_inbox_commands::poll_pull_request_inbox,
            pull_request_inbox_commands::list_pull_request_inbox,
            pull_request_inbox_commands::list_saved_pr_inbox_filters,
            pull_request_inbox_commands::upsert_saved_pr_inbox_filter,
            pull_request_inbox_commands::delete_saved_pr_inbox_filter,
            pull_request_inbox_commands::get_pr_inbox_last_used_filter,
            pull_request_inbox_commands::set_pr_inbox_last_used_filter,
            saved_pr_view_commands::list_saved_pr_views,
            saved_pr_view_commands::upsert_saved_pr_view,
            saved_pr_view_commands::delete_saved_pr_view,
            saved_pr_view_commands::reorder_saved_pr_views,
            saved_pr_view_commands::preview_saved_pr_view_matches,
            saved_pr_view_commands::list_saved_pr_view_matches,
            review_draft_commands::save_review_draft,
            review_draft_commands::delete_draft_comment,
            review_draft_commands::discard_review_draft,
            review_draft_commands::confirm_review_draft_submission,
            review_draft_commands::reopen_unconfirmed_review_draft,
            review_draft_commands::submit_review_draft,
            review_draft_commands::reconcile_review_draft_submission,
            review_draft_commands::compute_anchor_context_hash,
            review_draft_commands::reconcile_review_draft_anchors,
            review_analysis_commands::analyze_pull_request,
            review_analysis_commands::resolve_review_pull_request_id,
            review_analysis_commands::get_review_analysis_manifest,
            review_analysis_commands::get_review_analysis_page,
            review_analysis_commands::set_review_density,
            review_analysis_commands::get_review_density,
            review_analysis_commands::set_review_node_expanded,
            review_analysis_commands::set_review_nodes_expanded,
            review_analysis_commands::get_review_node_expansions,
            review_analysis_commands::rank_pull_request_inbox,
            review_analysis_commands::get_review_file_diff,
            review_analysis_commands::get_review_image_diff,
            review_analysis_commands::read_review_image_blob,
            review_mark_commands::set_review_mark,
            review_mark_commands::clear_review_mark,
            review_mark_commands::list_review_marks,
            local_pull_request_commands::create_local_pull_request,
            local_pull_request_commands::advance_local_pull_request,
            local_merge_commands::merge_local_pull_request,
            local_pull_request_commands::open_local_pull_request,
            local_pull_request_commands::list_local_pull_requests,
            local_pull_request_commands::read_local_pull_request_diff,
            branch_hygiene_commands::classify_branch_hygiene,
            repository_insights_commands::get_repository_coupling,
            branch_hygiene_commands::remove_branch_and_worktree,
            branch_hygiene_commands::undo_branch_removal,
            local_review_thread_commands::reply_local_review_thread,
            local_review_thread_commands::resolve_local_review_thread,
            local_review_thread_commands::list_local_review_threads,
            local_check_commands::put_local_check_definition,
            local_check_commands::list_local_check_definitions,
            local_check_commands::remove_local_check_definition,
            local_check_commands::run_local_checks,
            local_check_commands::get_latest_local_check_run,
            preview_commands::save_preview_proposal,
            preview_commands::read_preview_configuration_source,
            preview_commands::export_preview_configuration,
            preview_commands::write_preview_configuration,
            preview_commands::authorize_preview_configuration,
            preview_commands::revoke_preview_authorization,
            preview_commands::approve_preview_configuration,
            preview_commands::get_preview_configuration,
            preview_commands::resolve_preview_identity,
            preview_commands::start_preview,
            preview_commands::get_preview_session,
            preview_commands::stop_preview,
            preview_commands::open_preview_webview,
            preview_commands::set_preview_viewport,
            preview_commands::navigate_preview,
            preview_commands::close_preview_webview,
            preview_commands::get_preview_adapter,
            preview_commands::focus_preview_instance,
            local_agent_review_commands::start_local_agent_review,
            local_agent_review_commands::get_local_agent_review_capability,
            local_agent_review_commands::list_local_agent_reviews,
            local_agent_review_commands::settle_local_agent_suggestion,
            oauth_commands::get_provider_oauth_availability,
            oauth_commands::begin_provider_sign_in,
            oauth_commands::poll_provider_sign_in,
            oauth_commands::cancel_provider_sign_in,
            oauth_commands::open_provider_sign_in_verification,
            ipc::feedback::get_feedback_kinds,
            ipc::feedback::submit_feedback,
            ipc::feedback::capture_feedback_view,
            ipc::feedback::get_feedback_log_preview,
            ipc::feedback::validate_feedback_image,
            ipc::get_commit_graph,
            ipc::get_commit_index_status,
            ipc::get_message_insights,
            ipc::get_file_hotspots,
            ipc::get_ownership_gaps,
            ipc::get_commit_index_progress,
            ipc::get_repository_activity,
            ipc::get_commit_range,
            ipc::get_commit_position,
            ipc::get_graph_date_map,
            ipc::get_graph_date_selection,
            ipc::get_graph_heat_range,
            ipc::get_commit_graph_page,
            ipc::get_commit_graph_refs_page,
            ipc::search_history,
            ipc::issue_job_sequence,
            ipc::get_job_progress,
            ipc::cancel_job,
            ipc::list_branches,
            ipc::get_changelog,
            ipc::checkout_branch,
            ipc::checkout_commit,
            ipc::get_commit_identity,
            ipc::create_commit,
            ipc::amend_commit,
            ipc::reset_branch,
            ipc::revert_commit,
            ipc::cherry_pick_commits,
            ipc::continue_cherry_pick,
            ipc::abort_cherry_pick,
            ipc::skip_cherry_pick,
            ipc::cherry_pick_in_progress,
            ipc::apply_history_edit,
            ipc::preview_destructive_operation,
            ipc::inspect_context_target,
            ipc::create_branch,
            ipc::delete_branch,
            ipc::rename_branch,
            ipc::set_branch_upstream,
            ipc::create_tag,
            ipc::list_remotes,
            ipc::fetch_remote,
            ipc::push_branch,
            ipc::push_refspec,
            ipc::delete_remote_branch,
            provider_commands::open_change_request_in_browser,
            provider_commands::check_start_pull_request,
            provider_commands::start_pull_request_in_browser,
            ipc::pull_branch,
            ipc::get_repository_status,
            ipc::get_repository_settings,
            ipc::set_repository_settings,
            ipc::set_os_sandbox_agents_enabled,
            ipc::get_repository_command_options,
            ipc::set_repository_command_options,
            ipc::get_repository_change_token,
            ipc::watch_repository,
            ipc::unwatch_repository,
            ipc::list_submodules,
            ipc::inspect_submodule,
            ipc::init_submodule,
            ipc::sync_submodule_url,
            ipc::update_submodule_to_recorded_commit,
            ipc::remove_submodule,
            ipc::list_subtrees,
            ipc::add_subtree,
            ipc::pull_subtree,
            ipc::list_stashes,
            ipc::save_stash,
            ipc::apply_stash,
            ipc::pop_stash,
            ipc::drop_stash,
            ipc::get_worktree_wip_diff,
            ipc::list_diff_files,
            ipc::resolve_merge_base,
            ipc::get_diff_file,
            ipc::read_image_blob,
            ipc::get_file_history,
            ipc::get_file_blame,
            ipc::get_diff_file_stats,
            ipc::get_diff_context,
            ipc::read_working_file,
            ipc::save_working_file,
            ipc::stage_file,
            ipc::ignore_file,
            ipc::open_workdir_file,
            ipc::reveal_workdir_file,
            ipc::unstage_file,
            ipc::stage_hunk,
            ipc::unstage_hunk,
            ipc::discard_hunk,
            ipc::apply_patch,
            ipc::create_patch_from_commit,
            ipc::build_rebase_plan,
            ipc::get_rebase_availability,
            ipc::parse_rebase_plan,
            ipc::execute_rebase_plan,
            ipc::continue_rebase_plan,
            ipc::list_rebase_recoveries,
            ipc::abort_rebase,
            ipc::get_merge_conflicts,
            ipc::resolve_merge_conflicts,
            ipc::list_worktrees,
            ipc::add_worktree,
            ipc::add_detached_worktree,
            ipc::remove_worktree,
            ipc::remove_worktree_registration,
            ipc::remove_worktree_with_branch,
            ipc::set_worktree_lock,
            ipc::prune_worktrees,
            ipc::list_agent_worktree_leases,
            ipc::break_agent_worktree_lease,
            ipc::list_remote_worker_profiles,
            ipc::provision_remote_worker_resources,
            ipc::launch_remote_worker,
            ipc::get_worktree_state,
            ipc::get_worktree_states,
            ipc::get_worktree_view_state,
            ipc::patch_worktree_view_state,
            ipc::get_signing_settings,
            ipc::set_global_signing_value,
            ipc::get_app_settings,
            ipc::save_app_settings,
            ipc::get_workspace_session,
            ipc::save_workspace_session,
            ipc::get_store_identity,
            ipc::get_application_identity,
            ipc::open_repository,
            ipc::pick_clone_destination,
            ipc::canonicalize_repository_path,
            ipc::probe_repository_path,
            ipc::list_repository_grants,
            ipc::revoke_repository_grant,
            repository_provider_link_commands::resolve_repository_provider_link,
            repository_provider_link_commands::link_review_tab_repository,
            repository_provider_link_commands::resolve_local_repository_for_provider_remote,
            repository_provider_link_commands::resolve_local_repository_id,
            repository_provider_link_commands::resolve_remote_branch_review,
            repository_provider_link_commands::resolve_review_tab_repository,
            remote_connections::register_window,
            remote_connections::connect,
            remote_connections::close_window,
            remote_connections::subscribe_remote_worker_output,
            remote_connections::acknowledge_remote_worker_output,
            remote_connections::list_ssh_config_hosts,
            remote_connections::list_remote_directory,
            remote_connections::remote_host_specs,
            remote_connections::start_remote_clone,
            remote_connections::cancel_remote_clone,
            local_clone::start_local_clone,
            local_clone::cancel_local_clone,
            remote_consent::prepare_remote_deployment_consent,
            remote_consent::prepare_remote_worker_consent,
            remote_consent::grant_remote_deployment_consent,
            remote_consent::revoke_remote_deployment_consent,
            remote_consent::list_remote_deployment_consent,
            stack_commands::list_stacks_for_repository,
            stack_commands::adopt_stack_candidate,
            stack_commands::get_worktree_overlaps,
            stack_commands::stack_revision,
            stack_commands::list_dropped_entity_changes,
            stack_commands::mark_dropped_entity_change_reviewed,
            stack_commands::get_stack,
            stack_commands::reconcile_stack,
            stack_commands::read_stack_branch_summaries,
            stack_commands::create_stack,
            stack_commands::update_stack,
            stack_commands::preview_stack_restack,
            stack_commands::apply_stack_restack,
            stack_commands::preview_stack_submission,
            stack_commands::confirm_stack_submission,
            stack_commands::continue_stack_restack,
            stack_commands::skip_stack_restack_node,
            stack_commands::abort_stack_restack,
            stack_commands::restore_stack_backup,
            stack_commands::refresh_stack_restore_checkouts,
            stack_commands::get_stack_operation,
            stack_commands::recover_uncertain_stack_submission,
            stack_commands::list_incomplete_stack_operations,
            stack_commands::list_recoverable_stack_operations,
            stack_commands::list_stack_restore_points,
            stack_commands::preview_stack_import,
            stack_commands::confirm_stack_import,
            stack_commands::get_stack_provider_projection,
            stack_commands::get_stack_navigation_view,
            stack_commands::detect_stack_merge,
            stack_commands::reparent_stack_onto_merged_upstream,
            ipc::history_purge::purge_history,
            ipc::history_purge::undo_history_purge,
            ipc::history_purge::finalize_history_purge,
            ipc::history_purge::list_history_purges,
            ipc::history_purge::get_history_size,
            branch_integration_commands::preview_branch_integration,
            branch_integration_commands::list_branch_integration_sessions,
            branch_integration_commands::list_branch_integration_moved_commits,
            branch_integration_commands::integrate_branches,
            branch_integration_commands::get_branch_integration_conflicts,
            branch_integration_commands::resolve_branch_integration_conflicts,
            branch_integration_commands::continue_branch_integration_merge,
            branch_integration_commands::abort_branch_integration_merge,
            branch_integration_commands::continue_branch_integration_rebase,
            branch_integration_commands::abort_branch_integration_rebase,
            branch_integration_commands::undo_branch_integration,
            dependency_insights_commands::analyze_dependencies,
            dependency_insights_commands::get_dependency_insight,
            dependency_insights_commands::compare_dependencies,
            dependency_insights_commands::get_advisory_corpus_status,
            dependency_insights_commands::get_scheduled_advisory_corpus_status,
            dependency_insights_commands::sync_advisory_corpus,
            dependency_insights_commands::scan_dependencies_online,
        ])
        .events(tauri_specta::collect_events![agent_run_commands::AgentRunLifecycleEvent])
        .constant(
            "PR_INBOX_CONSTANTS",
            PrInboxBindingConstants {
                changed_event: shared_types::pull_request_inbox::PR_INBOX_CHANGED_EVENT,
                list_limit: shared_types::pull_request_inbox::PR_INBOX_LIST_LIMIT,
            },
        )
        .constant(
            "ISSUE_TRACKER_CONSTANTS",
            IssueTrackerBindingConstants {
                max_prefixes: shared_types::MAX_REPOSITORY_ISSUE_PREFIXES,
            },
        )
        .typ::<shared_types::remote_connect::RemoteRepositoryEvent>()
        .typ::<shared_types::agent_runtime::AgentRunEvent>()
        .typ::<shared_types::remote_connect::RemoteConnectionCatalog>()
        .typ::<shared_types::remote_connect::RemoteConnectIntent>()
        .typ::<shared_types::remote_connect::RemoteConnectFailure>()
        .typ::<shared_types::remote_clone::RemoteCloneFailure>()
        .typ::<shared_types::remote_clone::CloneProgressFrame>()
        .typ::<shared_types::remote_clone::LocalCloneProgressEvent>()
        .typ::<shared_types::pull_request_inbox::PrInboxChangedEvent>()
        .typ::<remote_connections::workers::RemoteWorkerOutputEvent>()
        .typ::<shared_types::remote_consent::RemoteDeploymentTarget>()
        .typ::<shared_types::remote_consent::RemoteDeploymentConsentRequest>()
        .typ::<shared_types::remote_consent::RemoteDeploymentConsentGrant>()
        .typ::<shared_types::remote_consent::RemoteDeploymentConsentList>()
        .typ::<shared_types::remote_connect::SshConfigHosts>()
        .typ::<shared_types::remote_connect::RemoteDirectoryRequest>()
        .typ::<shared_types::remote_connect::RemoteDirectoryListing>()
        .typ::<shared_types::AgentWorktreeLease>()
        .typ::<shared_types::AnchorResolution>()
        .typ::<shared_types::TrackerConnection>()
        .typ::<shared_types::TrackerSource>()
        .typ::<shared_types::JiraTransition>()
        .typ::<shared_types::RepositoryTrackerBinding>()
        .typ::<shared_types::TrackerIssueOutcome>()
        .typ::<shared_types::TrackerIssueListOutcome>()
        .typ::<shared_types::Stack>()
        .typ::<shared_types::StackReconciliation>()
        .typ::<shared_types::ObservedBranchTip>()
        .typ::<shared_types::StackImportPreview>()
        .typ::<shared_types::StackOperation>()
        .typ::<shared_types::StackPreview>()
        .typ::<shared_types::StackProviderProjection>()
        .typ::<shared_types::ReviewAnalysis>()
        .typ::<shared_types::SetReviewDensityRequest>()
        .typ::<shared_types::SetReviewNodeExpandedRequest>()
        .typ::<shared_types::SetReviewNodesExpandedRequest>()
        .typ::<shared_types::ReviewNodeExpansion>()
        .typ::<shared_types::InboxRanking>();
    StableSpectaBuilder { inner }
}
