use diesel::prelude::*;
use store::SQL_TABLE_NAMES;
use store::sql_schema::{
    advisory_corpus_pointer, agent_artifacts, agent_egress_allowed, agent_egress_allowed_overflow,
    agent_egress_denial_overflow, agent_egress_denials, agent_egress_host_approvals,
    agent_run_inbox_wakes, agent_run_process_identity, agent_run_provenance, agent_run_steps,
    agent_run_unread_output, agent_run_usage, agent_run_user_layers, agent_runs, agent_tool_calls,
    bus_clock_state, bus_deliveries, bus_grants, bus_mailboxes, bus_messages, bus_principals,
    bus_retention_cursor, bus_threads, conditional_request_validator, conflict_agent_drafts,
    dependency_analysis_provenance, draft_comment, dropped_entity_change, durable_account_registry,
    durable_app_settings, durable_authorized_repositories, durable_import_completion,
    durable_provider_profiles, durable_remote_deployment_consent, durable_repository_configuration,
    durable_tracker_bindings, durable_tracker_connections, durable_workspace_session,
    durable_worktree_view_state, flow_definitions, flow_execution_agent_runs, flow_executions,
    flow_simulations, flow_versions, local_agent_review_reports, local_agent_review_suggestions,
    local_check_definitions, local_check_runs, local_pull_request_projection,
    local_task_launch_profile, mcp_approval_boundaries, mcp_approval_policy_digests,
    mcp_approval_scope, mcp_server_activations, mcp_tool_approvals, microvm_residue,
    microvm_sessions, model_account_pool_state, model_pool_bindings, model_pool_capacity_samples,
    pool_history_retention_settings, pr_inbox_last_used_filter, preview_mapping, preview_sessions,
    preview_settings, preview_vm_ownership, programme, programme_approval, programme_build_window,
    programme_decision, programme_dependency, programme_group, programme_pr, programme_question,
    programme_read_mark, provider_account, provider_account_team, provider_account_team_refresh,
    provider_repository, pull_request, pull_request_cache_revision, pull_request_inbox_entry,
    pull_request_inbox_state, pull_request_review_comparison,
    pull_request_review_publication_state, pull_request_reviewer, pull_request_sync_state,
    recent_repository, recent_repository_import, repository, repository_command_options,
    repository_configuration_legacy_keys, repository_provider_link, repository_settings,
    review_analysis, review_analysis_chunk, review_analysis_configured_teammate,
    review_analysis_file_index, review_analysis_node_expansion, review_analysis_sections,
    review_analysis_settings, review_draft, review_mark, review_mark_head, saved_pr_inbox_filter,
    saved_pr_view, saved_pr_view_preset_seed, stack, stack_edge, stack_frozen_branch, stack_import,
    stack_native_chain_override, stack_node, stack_operation, stack_operation_restore_edge,
    stack_operation_step, stack_provider_binding, stack_recorded_resolution, stack_revision,
    worktree,
};

use crate::sql_support::{open_in, scratch, user_table_names};

const ZERO_ROWS: i64 = 0;
const USAGE_RUN_ID: &str = "schema-usage-run";
const EXPECTED_USAGE_INPUT_TOKENS: i64 = 13;

#[test]
fn artifact_table_is_in_the_complete_sql_catalog() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let catalogued = user_table_names(&mut connection);
    assert!(!catalogued.is_empty());
    assert!(catalogued.iter().any(|name| name == "agent_artifacts"));
    assert!(SQL_TABLE_NAMES.contains(&"agent_artifacts"));
    assert_eq!(catalogued.len(), SQL_TABLE_NAMES.len());
}

#[test]
fn every_declared_column_survives_the_applied_migrations() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut covered = 0usize;

    let run_identity_rows = agent_runs::table
        .select((
            agent_runs::run_id,
            agent_runs::run_group_id,
            agent_runs::repository_id,
            agent_runs::worktree_id,
            agent_runs::worktree_path,
            agent_runs::worktree_admin_identity,
            agent_runs::kind,
            agent_runs::task_ref,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, Option<String>, Option<String>, Option<String>, String, String)>(&mut connection)
        .expect("agent runs identity projection");
    let run_state_rows = agent_runs::table
        .select((
            agent_runs::state,
            agent_runs::required_isolation,
            agent_runs::actual_isolation,
            agent_runs::attempt,
            agent_runs::revision,
            agent_runs::lease_id,
            agent_runs::lease_fence,
            agent_runs::owner_instance_id,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, Option<String>, i64, i64, Option<String>, Option<i64>, Option<String>)>(&mut connection)
        .expect("agent runs state projection");
    let run_end_rows = agent_runs::table
        .select((
            agent_runs::disposition,
            agent_runs::failure_code,
            agent_runs::created_at_ms,
            agent_runs::updated_at_ms,
            agent_runs::ended_at_ms,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, Option<String>, i64, i64, Option<i64>)>(&mut connection)
        .expect("agent runs end projection");
    assert!(run_identity_rows.is_empty());
    assert!(run_state_rows.is_empty());
    assert!(run_end_rows.is_empty());
    let run_input_rows = agent_runs::table
        .select(agent_runs::input_json)
        .limit(ZERO_ROWS)
        .load::<Option<String>>(&mut connection)
        .expect("agent run input projection");
    assert!(run_input_rows.is_empty());
    let run_wait_rows = agent_runs::table
        .select((agent_runs::waiting_reset_at_ms, agent_runs::resume_session_id))
        .limit(ZERO_ROWS)
        .load::<(Option<i64>, Option<String>)>(&mut connection)
        .expect("agent run wait projection");
    assert!(run_wait_rows.is_empty());
    covered += 1;

    let process_identity_rows = agent_run_process_identity::table
        .select((
            agent_run_process_identity::run_id,
            agent_run_process_identity::attempt,
            agent_run_process_identity::fence,
            agent_run_process_identity::identity_json,
            agent_run_process_identity::observed_exit,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i64, i64, Option<String>, i32)>(&mut connection)
        .expect("agent run process identity projection");
    assert!(process_identity_rows.is_empty());
    covered += 1;

    diesel::sql_query("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
        .bind::<diesel::sql_types::Text, _>(USAGE_RUN_ID)
        .bind::<diesel::sql_types::Text, _>("schema-usage-group")
        .bind::<diesel::sql_types::Text, _>("schema-usage-repository")
        .bind::<diesel::sql_types::Text, _>("local_task")
        .bind::<diesel::sql_types::Text, _>("schema-usage-task")
        .bind::<diesel::sql_types::Text, _>("queued")
        .bind::<diesel::sql_types::Text, _>("direct_process")
        .bind::<diesel::sql_types::BigInt, _>(0)
        .bind::<diesel::sql_types::BigInt, _>(0)
        .bind::<diesel::sql_types::Text, _>("none")
        .bind::<diesel::sql_types::BigInt, _>(0)
        .bind::<diesel::sql_types::BigInt, _>(0)
        .execute(&mut connection)
        .expect("usage projection run");
    diesel::sql_query("INSERT INTO agent_run_usage (run_id, input_tokens) VALUES (?, ?)")
        .bind::<diesel::sql_types::Text, _>(USAGE_RUN_ID)
        .bind::<diesel::sql_types::BigInt, _>(EXPECTED_USAGE_INPUT_TOKENS)
        .execute(&mut connection)
        .expect("usage projection row");

    let usage_rows = agent_run_usage::table
        .select((
            agent_run_usage::run_id,
            agent_run_usage::input_tokens,
            agent_run_usage::output_tokens,
            agent_run_usage::cached_input_tokens,
            agent_run_usage::cache_creation_input_tokens,
            agent_run_usage::cost_micros_usd,
        ))
        .load::<(String, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>)>(
            &mut connection,
        )
        .expect("agent run usage projection");
    assert!(!usage_rows.is_empty());
    assert_eq!(usage_rows.len(), 1);
    assert_eq!(usage_rows[0].1, Some(EXPECTED_USAGE_INPUT_TOKENS));
    assert_eq!(usage_rows[0].2, None);
    covered += 1;

    let unread_output_rows = agent_run_unread_output::table
        .select((agent_run_unread_output::run_id, agent_run_unread_output::state))
        .limit(ZERO_ROWS)
        .load::<(String, String)>(&mut connection)
        .expect("agent run unread output projection");
    assert!(unread_output_rows.is_empty());
    covered += 1;

    let inbox_wake_rows = agent_run_inbox_wakes::table
        .select((
            agent_run_inbox_wakes::run_id,
            agent_run_inbox_wakes::delivery_id,
            agent_run_inbox_wakes::wake_revision,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, i64)>(&mut connection)
        .expect("agent run inbox wake projection");
    assert!(inbox_wake_rows.is_empty());
    covered += 1;

    let artifact_rows = agent_artifacts::table
        .select((
            agent_artifacts::id,
            agent_artifacts::run_id,
            agent_artifacts::step_sequence,
            agent_artifacts::kind,
            agent_artifacts::relative_path,
            agent_artifacts::sha256_hex,
            agent_artifacts::size_bytes,
            agent_artifacts::created_at_ms,
            agent_artifacts::expires_at_ms,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, Option<i64>, String, String, String, i64, i64, Option<i64>)>(
            &mut connection,
        )
        .expect("agent artifact projection");
    assert!(artifact_rows.is_empty());
    covered += 1;

    let step_identity_rows = agent_run_steps::table
        .select((
            agent_run_steps::event_sequence,
            agent_run_steps::run_id,
            agent_run_steps::sequence,
            agent_run_steps::attempt,
            agent_run_steps::revision,
            agent_run_steps::run_state,
        ))
        .limit(ZERO_ROWS)
        .load::<(i64, String, i64, i64, i64, String)>(&mut connection)
        .expect("agent run steps identity projection");
    let step_outcome_rows = agent_run_steps::table
        .select((
            agent_run_steps::kind,
            agent_run_steps::state,
            agent_run_steps::started_at_ms,
            agent_run_steps::finished_at_ms,
            agent_run_steps::failure_code,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, i64, Option<i64>, Option<String>)>(&mut connection)
        .expect("agent run steps outcome projection");
    assert!(step_identity_rows.is_empty());
    assert!(step_outcome_rows.is_empty());
    covered += 1;

    let provenance_rows = agent_run_provenance::table
        .select((
            agent_run_provenance::run_id,
            agent_run_provenance::fence,
            agent_run_provenance::record_json,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i64, String)>(&mut connection)
        .expect("agent run provenance projection");
    assert!(provenance_rows.is_empty());
    covered += 1;
    let pool_rows = model_account_pool_state::table
        .select((model_account_pool_state::record_key, model_account_pool_state::state_json))
        .limit(ZERO_ROWS)
        .load::<(Option<i32>, String)>(&mut connection)
        .expect("model account pool projection");
    assert!(pool_rows.is_empty());
    covered += 1;
    let binding_identity_rows = model_pool_bindings::table
        .select((
            model_pool_bindings::run_id,
            model_pool_bindings::generation,
            model_pool_bindings::account_id,
            model_pool_bindings::model,
            model_pool_bindings::lane,
            model_pool_bindings::vendor,
            model_pool_bindings::version,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i64, String, Option<String>, Option<String>, Option<String>, Option<String>)>(&mut connection)
        .expect("model pool binding identity projection");
    let binding_window_rows = model_pool_bindings::table
        .select((
            model_pool_bindings::taken_at_ms,
            model_pool_bindings::released_at_ms,
            model_pool_bindings::limit_kind,
            model_pool_bindings::limit_source,
            model_pool_bindings::reset_kind,
            model_pool_bindings::reset_at_ms,
        ))
        .limit(ZERO_ROWS)
        .load::<(Option<i64>, Option<i64>, Option<String>, Option<String>, Option<String>, Option<i64>)>(&mut connection)
        .expect("model pool binding window projection");
    assert!(binding_identity_rows.is_empty());
    assert!(binding_window_rows.is_empty());
    covered += 1;
    let capacity_sample_rows = model_pool_capacity_samples::table
        .select((
            model_pool_capacity_samples::id,
            model_pool_capacity_samples::observed_at_ms,
            model_pool_capacity_samples::eligible_slots,
            model_pool_capacity_samples::cooling_slots,
        ))
        .limit(ZERO_ROWS)
        .load::<(Option<i64>, i64, i64, i64)>(&mut connection)
        .expect("model pool capacity sample projection");
    assert!(capacity_sample_rows.is_empty());
    covered += 1;
    let retention_rows = pool_history_retention_settings::table
        .select((
            pool_history_retention_settings::singleton,
            pool_history_retention_settings::terminal_run_age_ms,
            pool_history_retention_settings::max_terminal_runs,
            pool_history_retention_settings::binding_age_ms,
            pool_history_retention_settings::max_bindings,
            pool_history_retention_settings::capacity_sample_limit,
            pool_history_retention_settings::sweep_generation,
            pool_history_retention_settings::sweep_status,
            pool_history_retention_settings::sweep_failure_reason,
        ))
        .limit(ZERO_ROWS)
        .load::<(i32, i64, i64, Option<i64>, Option<i64>, i64, i64, String, Option<String>)>(
            &mut connection,
        )
        .expect("pool history retention projection");
    assert!(retention_rows.is_empty());
    covered += 1;
    let legacy_keys = repository_configuration_legacy_keys::table
        .select((
            repository_configuration_legacy_keys::record_key,
            repository_configuration_legacy_keys::original_payload,
            repository_configuration_legacy_keys::upgraded_payload,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, Vec<u8>, Vec<u8>)>(&mut connection)
        .expect("repository configuration legacy keys projection");
    assert!(legacy_keys.is_empty());
    covered += 1;
    let tool_call_rows = agent_tool_calls::table
        .select((
            agent_tool_calls::run_id,
            agent_tool_calls::sequence,
            agent_tool_calls::fence,
            agent_tool_calls::record_json,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i64, i64, String)>(&mut connection)
        .expect("agent tool calls projection");
    assert!(tool_call_rows.is_empty());
    covered += 1;
    let activation_rows = mcp_server_activations::table
        .select((
            mcp_server_activations::repository_identity,
            mcp_server_activations::server_id,
            mcp_server_activations::definition_digest,
            mcp_server_activations::active,
            mcp_server_activations::updated_at_ms,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, bool, i64)>(&mut connection)
        .expect("MCP server activation projection");
    assert!(activation_rows.is_empty());
    covered += 1;
    let approval_scope_rows = mcp_approval_scope::table
        .select((mcp_approval_scope::singleton, mcp_approval_scope::scope))
        .limit(ZERO_ROWS)
        .load::<(i32, String)>(&mut connection)
        .expect("MCP approval scope projection");
    assert!(approval_scope_rows.is_empty());
    covered += 1;
    let approval_digest_rows = mcp_approval_policy_digests::table
        .select((
            mcp_approval_policy_digests::repository_identity,
            mcp_approval_policy_digests::active_digest,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String)>(&mut connection)
        .expect("MCP approval policy digest projection");
    assert!(approval_digest_rows.is_empty());
    covered += 1;
    let approval_boundary_rows = mcp_approval_boundaries::table
        .select((
            mcp_approval_boundaries::repository_identity,
            mcp_approval_boundaries::last_invalidated_approval_id,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i64)>(&mut connection)
        .expect("MCP approval boundary projection");
    assert!(approval_boundary_rows.is_empty());
    covered += 1;
    let approval_rows = mcp_tool_approvals::table
        .select((
            mcp_tool_approvals::id,
            mcp_tool_approvals::scope,
            mcp_tool_approvals::run_id,
            mcp_tool_approvals::repository_identity,
            mcp_tool_approvals::origin_repository_identity,
            mcp_tool_approvals::configuration_digest,
            mcp_tool_approvals::tool,
        ))
        .limit(ZERO_ROWS)
        .load::<(i64, String, String, String, String, String, String)>(&mut connection)
        .expect("MCP tool approvals projection");
    assert!(approval_rows.is_empty());
    covered += 1;

    let principal_rows = bus_principals::table
        .select(bus_principals::id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("bus principal projection");
    assert!(principal_rows.is_empty());
    covered += 1;
    let mailbox_rows = bus_mailboxes::table
        .select(bus_mailboxes::principal_id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("bus mailbox projection");
    assert!(mailbox_rows.is_empty());
    covered += 1;
    let grant_rows = bus_grants::table
        .select(bus_grants::sender_id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("bus grant projection");
    assert!(grant_rows.is_empty());
    covered += 1;
    let thread_rows = bus_threads::table
        .select(bus_threads::id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("bus thread projection");
    assert!(thread_rows.is_empty());
    covered += 1;
    let message_rows = bus_messages::table
        .select(bus_messages::seq)
        .limit(ZERO_ROWS)
        .load::<i64>(&mut connection)
        .expect("bus message projection");
    assert!(message_rows.is_empty());
    covered += 1;
    let delivery_rows = bus_deliveries::table
        .select(bus_deliveries::message_seq)
        .limit(ZERO_ROWS)
        .load::<i64>(&mut connection)
        .expect("bus delivery sequence projection");
    assert!(delivery_rows.is_empty());
    covered += 1;
    let clock_rows = bus_clock_state::table
        .select(bus_clock_state::last_seen_ms)
        .load::<i64>(&mut connection)
        .expect("bus clock projection");
    assert_eq!(clock_rows.len(), 1);
    covered += 1;
    let retention_cursor_rows = bus_retention_cursor::table
        .select((bus_retention_cursor::sent_at_ms, bus_retention_cursor::seq))
        .load::<(i64, i64)>(&mut connection)
        .expect("bus retention cursor projection");
    assert_eq!(retention_cursor_rows.len(), 1);
    covered += 1;

    let durable_account_registry_rows = durable_account_registry::table
        .select((durable_account_registry::record_key, durable_account_registry::payload))
        .limit(ZERO_ROWS)
        .load::<(String, Vec<u8>)>(&mut connection)
        .expect("durable_account_registry projection");
    assert!(durable_account_registry_rows.is_empty());
    covered += 1;
    let durable_app_settings_rows = durable_app_settings::table
        .select((durable_app_settings::record_key, durable_app_settings::payload))
        .limit(ZERO_ROWS)
        .load::<(String, Vec<u8>)>(&mut connection)
        .expect("durable_app_settings projection");
    assert!(durable_app_settings_rows.is_empty());
    covered += 1;
    let local_task_launch_profile_rows = local_task_launch_profile::table
        .select((
            local_task_launch_profile::singleton,
            local_task_launch_profile::version,
            local_task_launch_profile::payload,
        ))
        .limit(ZERO_ROWS)
        .load::<(i32, i32, Vec<u8>)>(&mut connection)
        .expect("local task launch profile projection");
    assert!(local_task_launch_profile_rows.is_empty());
    covered += 1;
    let durable_authorized_repositories_rows = durable_authorized_repositories::table
        .select((
            durable_authorized_repositories::grantee,
            durable_authorized_repositories::record_key,
            durable_authorized_repositories::payload,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, Vec<u8>)>(&mut connection)
        .expect("durable_authorized_repositories projection");
    assert!(durable_authorized_repositories_rows.is_empty());
    covered += 1;
    let durable_import_completion_rows = durable_import_completion::table
        .select((
            durable_import_completion::singleton,
            durable_import_completion::migration_id,
            durable_import_completion::source_path,
            durable_import_completion::source_version,
            durable_import_completion::imported_counts,
        ))
        .limit(ZERO_ROWS)
        .load::<(i32, String, String, i32, String)>(&mut connection)
        .expect("durable_import_completion projection");
    assert!(durable_import_completion_rows.is_empty());
    covered += 1;
    let durable_provider_profiles_rows = durable_provider_profiles::table
        .select((durable_provider_profiles::record_key, durable_provider_profiles::payload))
        .limit(ZERO_ROWS)
        .load::<(String, Vec<u8>)>(&mut connection)
        .expect("durable_provider_profiles projection");
    assert!(durable_provider_profiles_rows.is_empty());
    covered += 1;
    let durable_remote_deployment_consent_rows = durable_remote_deployment_consent::table
        .select((
            durable_remote_deployment_consent::grantee,
            durable_remote_deployment_consent::record_key,
            durable_remote_deployment_consent::payload,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, Vec<u8>)>(&mut connection)
        .expect("durable_remote_deployment_consent projection");
    assert!(durable_remote_deployment_consent_rows.is_empty());
    covered += 1;
    let durable_repository_configuration_rows = durable_repository_configuration::table
        .select((
            durable_repository_configuration::record_key,
            durable_repository_configuration::payload,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, Vec<u8>)>(&mut connection)
        .expect("durable_repository_configuration projection");
    assert!(durable_repository_configuration_rows.is_empty());
    covered += 1;
    let durable_tracker_bindings_rows = durable_tracker_bindings::table
        .select((durable_tracker_bindings::record_key, durable_tracker_bindings::payload))
        .limit(ZERO_ROWS)
        .load::<(String, Vec<u8>)>(&mut connection)
        .expect("durable_tracker_bindings projection");
    assert!(durable_tracker_bindings_rows.is_empty());
    covered += 1;
    let durable_tracker_connections_rows = durable_tracker_connections::table
        .select((durable_tracker_connections::record_key, durable_tracker_connections::payload))
        .limit(ZERO_ROWS)
        .load::<(String, Vec<u8>)>(&mut connection)
        .expect("durable_tracker_connections projection");
    assert!(durable_tracker_connections_rows.is_empty());
    covered += 1;
    let durable_workspace_session_rows = durable_workspace_session::table
        .select((durable_workspace_session::record_key, durable_workspace_session::payload))
        .limit(ZERO_ROWS)
        .load::<(String, Vec<u8>)>(&mut connection)
        .expect("durable_workspace_session projection");
    assert!(durable_workspace_session_rows.is_empty());
    covered += 1;
    let durable_worktree_view_state_rows = durable_worktree_view_state::table
        .select((durable_worktree_view_state::record_key, durable_worktree_view_state::payload))
        .limit(ZERO_ROWS)
        .load::<(String, Vec<u8>)>(&mut connection)
        .expect("durable_worktree_view_state projection");
    assert!(durable_worktree_view_state_rows.is_empty());
    covered += 1;

    let repositories = repository::table
        .select((
            repository::id,
            repository::canonical_git_dir,
            repository::display_name,
            repository::last_opened_at,
            repository::pinned_rank,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i64, Option<i32>)>(&mut connection)
        .expect("repository projection");
    assert!(repositories.is_empty());
    covered += 1;

    let worktrees = worktree::table
        .select((
            worktree::id,
            worktree::repository_id,
            worktree::last_known_path,
            worktree::last_seen_at,
            worktree::presence,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i64, String)>(&mut connection)
        .expect("worktree projection");
    assert!(worktrees.is_empty());
    covered += 1;

    let accounts = provider_account::table
        .select((
            provider_account::id,
            provider_account::provider_kind,
            provider_account::deployment,
            provider_account::host,
            provider_account::origin,
            provider_account::remote_account_id,
            provider_account::credential_reference,
            provider_account::login,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String, String, String, Option<String>)>(
            &mut connection,
        )
        .expect("provider account projection");
    assert!(accounts.is_empty());
    covered += 1;

    let provider_repositories = provider_repository::table
        .select((
            provider_repository::id,
            provider_repository::provider_account_id,
            provider_repository::remote_repository_id,
            provider_repository::display_name,
            provider_repository::full_path,
            provider_repository::superseded,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String, bool)>(&mut connection)
        .expect("provider repository projection");
    assert!(provider_repositories.is_empty());
    covered += 1;

    let pull_requests = pull_request::table
        .select((
            pull_request::id,
            pull_request::provider_repository_id,
            pull_request::remote_pull_request_id,
            pull_request::number,
            pull_request::title,
            pull_request::state,
            pull_request::head_oid,
            pull_request::fetched_at,
            pull_request::base_oid,
            pull_request::author,
            pull_request::labels_json,
            pull_request::review_decision,
            pull_request::provider_updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(
            String,
            String,
            String,
            i32,
            String,
            String,
            String,
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<i64>,
        )>(&mut connection)
        .expect("pull request projection");
    assert!(pull_requests.is_empty());
    covered += 1;

    let review_comparisons = pull_request_review_comparison::table
        .select((
            pull_request_review_comparison::pull_request_id,
            pull_request_review_comparison::provider_account_id,
            pull_request_review_comparison::provider_repository_id,
            pull_request_review_comparison::target_provider_repository_id,
            pull_request_review_comparison::target_ref,
            pull_request_review_comparison::target_tip_oid,
            pull_request_review_comparison::head_oid,
            pull_request_review_comparison::effective_base_oid,
            pull_request_review_comparison::reconciliation_digest,
            pull_request_review_comparison::candidate_metadata,
            pull_request_review_comparison::captured_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            i64,
        )>(&mut connection)
        .expect("pull request review comparison projection");
    assert!(review_comparisons.is_empty());
    covered += 1;

    let publication_states = pull_request_review_publication_state::table
        .select((
            pull_request_review_publication_state::pull_request_id,
            pull_request_review_publication_state::lifetime_epoch,
            pull_request_review_publication_state::publication_generation,
            pull_request_review_publication_state::projection_generation,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i64, i64, i64)>(&mut connection)
        .expect("pull request review publication state projection");
    assert!(publication_states.is_empty());
    covered += 1;

    let sync_states =
        pull_request_sync_state::table
            .select((
                pull_request_sync_state::provider_repository_id,
                pull_request_sync_state::generation,
                pull_request_sync_state::revision,
                pull_request_sync_state::status,
                pull_request_sync_state::next_cursor,
                pull_request_sync_state::last_attempt_at,
                pull_request_sync_state::last_page_at,
                pull_request_sync_state::last_complete_at,
                pull_request_sync_state::failure,
            ))
            .limit(ZERO_ROWS)
            .load::<(
                String,
                i64,
                i64,
                String,
                Option<String>,
                i64,
                Option<i64>,
                Option<i64>,
                Option<String>,
            )>(&mut connection)
            .expect("pull request sync state projection");
    assert!(sync_states.is_empty());
    covered += 1;

    let review_drafts = review_draft::table
        .select((
            review_draft::id,
            review_draft::pull_request_id,
            review_draft::local_repository_id,
            review_draft::worktree_id,
            review_draft::base_oid,
            review_draft::head_oid,
            review_draft::state,
            review_draft::verdict,
            review_draft::body,
            review_draft::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            String,
            String,
            String,
            i64,
        )>(&mut connection)
        .expect("review draft projection");
    assert!(review_drafts.is_empty());
    covered += 1;

    let local_pull_request_projections = local_pull_request_projection::table
        .select((
            local_pull_request_projection::repository_identity,
            local_pull_request_projection::local_pull_request_id,
            local_pull_request_projection::title,
            local_pull_request_projection::state,
            local_pull_request_projection::base_oid,
            local_pull_request_projection::head_oid,
            local_pull_request_projection::revision,
            local_pull_request_projection::revision_oid,
            local_pull_request_projection::projected_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String, String, i64, String, i64)>(&mut connection)
        .expect("local pull request projection projection");
    assert!(local_pull_request_projections.is_empty());
    covered += 1;

    let local_check_definition_rows = local_check_definitions::table
        .select((
            local_check_definitions::repository_identity,
            local_check_definitions::name,
            local_check_definitions::program,
            local_check_definitions::args_json,
            local_check_definitions::timeout_secs,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, i64)>(&mut connection)
        .expect("local check definitions projection");
    assert!(local_check_definition_rows.is_empty());
    covered += 1;

    let local_check_run_rows = local_check_runs::table
        .select((
            local_check_runs::repository_identity,
            local_check_runs::local_pull_request_id,
            local_check_runs::head_oid,
            local_check_runs::started_at,
            local_check_runs::finished_at,
            local_check_runs::run_json,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i64, i64, String)>(&mut connection)
        .expect("local check runs projection");
    assert!(local_check_run_rows.is_empty());
    covered += 1;

    let agent_review_reports = local_agent_review_reports::table
        .select((
            local_agent_review_reports::run_id,
            local_agent_review_reports::repository_identity,
            local_agent_review_reports::local_pull_request_id,
            local_agent_review_reports::source_revision_oid,
            local_agent_review_reports::dependency_audit,
            local_agent_review_reports::api_audit,
            local_agent_review_reports::created_at_ms,
            local_agent_review_reports::expires_at_ms,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String, String, i64, i64)>(&mut connection)
        .expect("local agent review reports projection");
    assert!(agent_review_reports.is_empty());
    covered += 1;

    let agent_review_suggestions = local_agent_review_suggestions::table
        .select((
            local_agent_review_suggestions::id,
            local_agent_review_suggestions::run_id,
            local_agent_review_suggestions::file_path,
            local_agent_review_suggestions::side,
            local_agent_review_suggestions::line,
            local_agent_review_suggestions::body,
            local_agent_review_suggestions::replacement,
            local_agent_review_suggestions::state,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, i64, String, Option<String>, String)>(
            &mut connection,
        )
        .expect("local agent review suggestions projection");
    assert!(agent_review_suggestions.is_empty());
    covered += 1;

    let conflict_drafts = conflict_agent_drafts::table
        .select((
            conflict_agent_drafts::run_id,
            conflict_agent_drafts::repository_identity,
            conflict_agent_drafts::operation_id,
            conflict_agent_drafts::branch_name,
            conflict_agent_drafts::bundle_json,
            conflict_agent_drafts::proposal_json,
            conflict_agent_drafts::state,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String, Option<String>, String)>(&mut connection)
        .expect("conflict agent draft projection");
    assert!(conflict_drafts.is_empty());
    covered += 1;

    let review_analyses = review_analysis::table
        .select((
            review_analysis::id,
            review_analysis::provider_account_id,
            review_analysis::provider_repository_id,
            review_analysis::pull_request_id,
            review_analysis::effective_base_oid,
            review_analysis::head_oid,
            review_analysis::schema_version,
            review_analysis::is_valid,
            review_analysis::payload,
            review_analysis::payload_bytes,
            review_analysis::reconciliation_digest,
            review_analysis::candidate_metadata,
            review_analysis::saved_at,
            review_analysis::invalidated_at,
            review_analysis::order_rule_digest,
        ))
        .limit(ZERO_ROWS)
        .load::<(
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            bool,
            Vec<u8>,
            i32,
            String,
            String,
            i64,
            Option<i64>,
            String,
        )>(&mut connection)
        .expect("review analysis projection");
    assert!(review_analyses.is_empty());
    covered += 1;

    let analysis_chunks = review_analysis_chunk::table
        .select((
            review_analysis_chunk::review_analysis_id,
            review_analysis_chunk::ordinal,
            review_analysis_chunk::stack_id,
            review_analysis_chunk::payload,
            review_analysis_chunk::payload_bytes,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i32, String, Vec<u8>, i32)>(&mut connection)
        .expect("review analysis chunk projection");
    assert!(analysis_chunks.is_empty());
    covered += 1;

    let analysis_file_index = review_analysis_file_index::table
        .select((
            review_analysis_file_index::review_analysis_id,
            review_analysis_file_index::file_id,
            review_analysis_file_index::ordinal,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, i32)>(&mut connection)
        .expect("review analysis file index projection");
    assert!(analysis_file_index.is_empty());
    covered += 1;

    let analysis_sections = review_analysis_sections::table
        .select((
            review_analysis_sections::review_analysis_id,
            review_analysis_sections::section_node_id,
            review_analysis_sections::file_id,
            review_analysis_sections::ordinal,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i32)>(&mut connection)
        .expect("review analysis sections projection");
    assert!(analysis_sections.is_empty());
    covered += 1;

    let configured_teammates = review_analysis_configured_teammate::table
        .select((
            review_analysis_configured_teammate::provider_account_id,
            review_analysis_configured_teammate::login,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String)>(&mut connection)
        .expect("review analysis configured teammate projection");
    assert!(configured_teammates.is_empty());
    covered += 1;

    let node_expansions = review_analysis_node_expansion::table
        .select((
            review_analysis_node_expansion::id,
            review_analysis_node_expansion::review_analysis_id,
            review_analysis_node_expansion::node_kind,
            review_analysis_node_expansion::file_id,
            review_analysis_node_expansion::section_id,
        ))
        .limit(ZERO_ROWS)
        .load::<(i64, String, String, String, Option<String>)>(&mut connection)
        .expect("review analysis node expansion projection");
    assert!(node_expansions.is_empty());
    covered += 1;

    let review_settings = review_analysis_settings::table
        .select((review_analysis_settings::provider_account_id, review_analysis_settings::density))
        .limit(ZERO_ROWS)
        .load::<(String, String)>(&mut connection)
        .expect("review analysis settings projection");
    assert!(review_settings.is_empty());
    covered += 1;

    let draft_comments = draft_comment::table
        .select((
            draft_comment::id,
            draft_comment::review_draft_id,
            draft_comment::path,
            draft_comment::side,
            draft_comment::line_start,
            draft_comment::line_end,
            draft_comment::context_hash,
            draft_comment::body,
            draft_comment::anchor_head_oid,
            draft_comment::anchor_state,
            draft_comment::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, i32, i32, String, String, String, String, i64)>(
            &mut connection,
        )
        .expect("draft comment projection");
    assert!(draft_comments.is_empty());
    covered += 1;

    let saved_views = saved_pr_view::table
        .select((
            saved_pr_view::id,
            saved_pr_view::name,
            saved_pr_view::validated_filter_json,
            saved_pr_view::sort_order,
            saved_pr_view::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i32, i64)>(&mut connection)
        .expect("saved pr view projection");
    assert!(saved_views.is_empty());
    covered += 1;

    let preset_seeds = saved_pr_view_preset_seed::table
        .select((
            saved_pr_view_preset_seed::provider_account_id,
            saved_pr_view_preset_seed::seeded_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i64)>(&mut connection)
        .expect("saved pr view preset seed projection");
    assert!(preset_seeds.is_empty());
    covered += 1;

    let repository_provider_links = repository_provider_link::table
        .select((
            repository_provider_link::id,
            repository_provider_link::local_repository_id,
            repository_provider_link::provider_repository_id,
            repository_provider_link::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i64)>(&mut connection)
        .expect("repository provider link projection");
    assert!(repository_provider_links.is_empty());
    covered += 1;

    let repository_setting_rows = repository_settings::table
        .select((
            repository_settings::repository_identity,
            repository_settings::structural_merge_enabled,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, bool)>(&mut connection)
        .expect("repository settings projection");
    assert!(repository_setting_rows.is_empty());
    covered += 1;

    let command_option_rows = repository_command_options::table
        .select((
            repository_command_options::repository_identity,
            repository_command_options::fetch_remote,
            repository_command_options::fetch_prune,
            repository_command_options::fetch_tags,
            repository_command_options::pull_policy,
            repository_command_options::push_remote,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, Option<String>, bool, bool, String, Option<String>)>(&mut connection)
        .expect("repository command options projection");
    assert!(command_option_rows.is_empty());
    covered += 1;

    let pull_request_reviewers = pull_request_reviewer::table
        .select((
            pull_request_reviewer::pull_request_id,
            pull_request_reviewer::reviewer_kind,
            pull_request_reviewer::reviewer_login,
            pull_request_reviewer::review_state,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String)>(&mut connection)
        .expect("pull request reviewer projection");
    assert!(pull_request_reviewers.is_empty());
    covered += 1;

    let inbox_entries = pull_request_inbox_entry::table
        .select((
            pull_request_inbox_entry::provider_account_id,
            pull_request_inbox_entry::bucket,
            pull_request_inbox_entry::pull_request_id,
            pull_request_inbox_entry::is_draft,
            pull_request_inbox_entry::sweep_generation,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, bool, i64)>(&mut connection)
        .expect("pull request inbox entry projection");
    assert!(inbox_entries.is_empty());
    covered += 1;

    let inbox_states = pull_request_inbox_state::table
        .select((
            pull_request_inbox_state::provider_account_id,
            pull_request_inbox_state::bucket,
            pull_request_inbox_state::sweep_generation,
            pull_request_inbox_state::status,
            pull_request_inbox_state::failure,
            pull_request_inbox_state::last_attempt_at,
            pull_request_inbox_state::last_complete_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, i64, String, Option<String>, i64, Option<i64>)>(&mut connection)
        .expect("pull request inbox state projection");
    assert!(inbox_states.is_empty());
    covered += 1;

    let saved_inbox_filters = saved_pr_inbox_filter::table
        .select((
            saved_pr_inbox_filter::id,
            saved_pr_inbox_filter::name,
            saved_pr_inbox_filter::validated_filter_json,
            saved_pr_inbox_filter::include_drafts,
            saved_pr_inbox_filter::sort_order,
            saved_pr_inbox_filter::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, Option<String>, bool, i32, i64)>(&mut connection)
        .expect("saved pr inbox filter projection");
    assert!(saved_inbox_filters.is_empty());
    covered += 1;

    let last_used_filters = pr_inbox_last_used_filter::table
        .select((
            pr_inbox_last_used_filter::slot,
            pr_inbox_last_used_filter::bucket,
            pr_inbox_last_used_filter::validated_filter_json,
            pr_inbox_last_used_filter::include_drafts,
            pr_inbox_last_used_filter::saved_filter_id,
            pr_inbox_last_used_filter::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(i32, String, Option<String>, bool, Option<String>, i64)>(&mut connection)
        .expect("pr inbox last used filter projection");
    assert!(last_used_filters.is_empty());
    covered += 1;

    let validators = conditional_request_validator::table
        .select((
            conditional_request_validator::account_scope,
            conditional_request_validator::request_key,
            conditional_request_validator::etag,
            conditional_request_validator::last_modified,
            conditional_request_validator::stored_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, Option<String>, Option<String>, i64)>(&mut connection)
        .expect("conditional request validator projection");
    assert!(validators.is_empty());
    covered += 1;

    let account_teams = provider_account_team::table
        .select((
            provider_account_team::provider_account_id,
            provider_account_team::organization_login,
            provider_account_team::team_slug,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String)>(&mut connection)
        .expect("provider account team projection");
    assert!(account_teams.is_empty());
    covered += 1;

    let team_refreshes = provider_account_team_refresh::table
        .select((
            provider_account_team_refresh::provider_account_id,
            provider_account_team_refresh::refreshed_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i64)>(&mut connection)
        .expect("provider account team refresh projection");
    assert!(team_refreshes.is_empty());
    covered += 1;

    let revisions = stack_revision::table
        .select((stack_revision::repository_identity, stack_revision::revision))
        .limit(ZERO_ROWS)
        .load::<(String, i64)>(&mut connection)
        .expect("stack revision projection");
    assert!(revisions.is_empty());
    covered += 1;

    let stacks = stack::table
        .select((
            stack::id,
            stack::repository_identity,
            stack::trunk_branch,
            stack::display_name,
            stack::schema_version,
            stack::provenance,
            stack::discovered_provider,
            stack::created_at,
            stack::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, Option<String>, i32, String, Option<String>, i64, i64)>(
            &mut connection,
        )
        .expect("stack projection");
    assert!(stacks.is_empty());
    covered += 1;

    let stack_nodes = stack_node::table
        .select((stack_node::stack_id, stack_node::branch_name, stack_node::tip_oid))
        .limit(ZERO_ROWS)
        .load::<(String, String, String)>(&mut connection)
        .expect("stack node projection");
    assert!(stack_nodes.is_empty());
    covered += 1;

    let stack_edges = stack_edge::table
        .select((
            stack_edge::stack_id,
            stack_edge::child_branch,
            stack_edge::parent_branch,
            stack_edge::fork_oid,
            stack_edge::is_primary,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, bool)>(&mut connection)
        .expect("stack edge projection");
    assert!(stack_edges.is_empty());
    covered += 1;

    let stack_provider_bindings = stack_provider_binding::table
        .select((
            stack_provider_binding::stack_id,
            stack_provider_binding::branch_name,
            stack_provider_binding::provider,
            stack_provider_binding::account_id,
            stack_provider_binding::remote_repository_id,
            stack_provider_binding::source_repository_id,
            stack_provider_binding::change_request_number,
            stack_provider_binding::last_seen_head_oid,
            stack_provider_binding::target_branch,
            stack_provider_binding::state,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String, Option<String>, i64, String, String, String)>(
            &mut connection,
        )
        .expect("stack provider binding projection");
    assert!(stack_provider_bindings.is_empty());
    covered += 1;

    let stack_imports = stack_import::table
        .select((
            stack_import::stack_id,
            stack_import::tool,
            stack_import::location,
            stack_import::detected_format,
            stack_import::detected_version,
            stack_import::imported_snapshot_digest,
            stack_import::imported_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String, String, i64)>(&mut connection)
        .expect("stack import projection");
    assert!(stack_imports.is_empty());
    covered += 1;

    let stack_operations = stack_operation::table
        .select((
            stack_operation::id,
            stack_operation::stack_id,
            stack_operation::repository_identity,
            stack_operation::kind,
            stack_operation::state,
            stack_operation::paused_json,
            stack_operation::failure_detail,
            stack_operation::created_at,
            stack_operation::updated_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String, Option<String>, Option<String>, i64, i64)>(
            &mut connection,
        )
        .expect("stack operation projection");
    assert!(stack_operations.is_empty());
    covered += 1;

    let stack_operation_steps = stack_operation_step::table
        .select((
            stack_operation_step::operation_id,
            stack_operation_step::ordinal,
            stack_operation_step::branch_name,
            stack_operation_step::action_json,
            stack_operation_step::state,
            stack_operation_step::resolution,
            stack_operation_step::action_version,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i32, String, String, String, Option<String>, i32)>(&mut connection)
        .expect("stack operation step projection");
    assert!(stack_operation_steps.is_empty());
    covered += 1;

    let stack_native_chain_overrides = stack_native_chain_override::table
        .select((
            stack_native_chain_override::stack_id,
            stack_native_chain_override::fork_branch,
            stack_native_chain_override::native_child_branch,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String)>(&mut connection)
        .expect("stack native chain override projection");
    assert!(stack_native_chain_overrides.is_empty());
    covered += 1;

    let stack_frozen_branches = stack_frozen_branch::table
        .select((stack_frozen_branch::stack_id, stack_frozen_branch::branch_name))
        .limit(ZERO_ROWS)
        .load::<(String, String)>(&mut connection)
        .expect("stack frozen branch projection");
    assert!(stack_frozen_branches.is_empty());
    covered += 1;

    let advisory_corpus_pointers = advisory_corpus_pointer::table
        .select((
            advisory_corpus_pointer::singleton,
            advisory_corpus_pointer::corpus_path,
            advisory_corpus_pointer::advisory_source,
            advisory_corpus_pointer::bundle_revision_sha256,
            advisory_corpus_pointer::fetched_at,
            advisory_corpus_pointer::freshness,
            advisory_corpus_pointer::occupied_bytes,
            advisory_corpus_pointer::budget_bytes,
            advisory_corpus_pointer::record_count,
        ))
        .limit(ZERO_ROWS)
        .load::<(i32, String, String, Option<String>, Option<i64>, String, i64, i64, i64)>(
            &mut connection,
        )
        .expect("advisory corpus pointer projection");
    assert!(advisory_corpus_pointers.is_empty());
    covered += 1;

    let dependency_analysis_provenances = dependency_analysis_provenance::table
        .select((
            dependency_analysis_provenance::repository_identity,
            dependency_analysis_provenance::head_oid,
            dependency_analysis_provenance::ecosystem,
            dependency_analysis_provenance::schema_version,
            dependency_analysis_provenance::advisory_source,
            dependency_analysis_provenance::bundle_revision_sha256,
            dependency_analysis_provenance::fetched_at,
            dependency_analysis_provenance::freshness,
            dependency_analysis_provenance::analyzed_at,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i32, String, Option<String>, Option<i64>, String, i64)>(
            &mut connection,
        )
        .expect("dependency analysis provenance projection");
    assert!(dependency_analysis_provenances.is_empty());
    covered += 1;

    let review_marks = review_mark::table
        .select((
            review_mark::provider_account_id,
            review_mark::provider_repository_id,
            review_mark::pull_request_id,
            review_mark::head_oid,
            review_mark::node_kind,
            review_mark::file_id,
            review_mark::section_id,
            review_mark::content_anchor,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String, String, String, Option<String>)>(
            &mut connection,
        )
        .expect("review mark projection");
    assert!(review_marks.is_empty());
    covered += 1;

    let review_mark_heads = review_mark_head::table
        .select((
            review_mark_head::provider_account_id,
            review_mark_head::provider_repository_id,
            review_mark_head::pull_request_id,
            review_mark_head::current_head_oid,
            review_mark_head::previous_head_oid,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, Option<String>)>(&mut connection)
        .expect("review mark head projection");
    assert!(review_mark_heads.is_empty());
    covered += 1;

    let _resolutions = stack_recorded_resolution::table
        .select((
            stack_recorded_resolution::repository_identity,
            stack_recorded_resolution::ancestor_tree_oid,
            stack_recorded_resolution::ours_tree_oid,
            stack_recorded_resolution::theirs_tree_oid,
            stack_recorded_resolution::resolved_tree_oid,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, String)>(&mut connection)
        .expect("stack recorded resolution projection");
    covered += 1;

    let restore_edges = stack_operation_restore_edge::table
        .select((
            stack_operation_restore_edge::operation_id,
            stack_operation_restore_edge::child_branch,
            stack_operation_restore_edge::parent_branch,
            stack_operation_restore_edge::fork_oid,
            stack_operation_restore_edge::is_primary,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, bool)>(&mut connection)
        .expect("stack operation restore edge projection");
    assert!(restore_edges.is_empty());
    covered += 1;

    let _dropped = dropped_entity_change::table
        .select((
            dropped_entity_change::id,
            dropped_entity_change::repository_identity,
            dropped_entity_change::stack_id,
            dropped_entity_change::branch_name,
            dropped_entity_change::entity_kind,
            dropped_entity_change::qualified_name,
            dropped_entity_change::file_path,
            dropped_entity_change::trunk_commit_oid,
            dropped_entity_change::resolved_commit_oid,
            dropped_entity_change::content_sha256,
            dropped_entity_change::dropped_text,
            dropped_entity_change::recorded_at_unix_ms,
            dropped_entity_change::reviewed_at_unix_ms,
        ))
        .limit(ZERO_ROWS)
        .load::<(
            i64,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            i64,
            Option<i64>,
        )>(&mut connection)
        .expect("dropped entity projection");
    covered += 1;

    let cache_revision_rows = pull_request_cache_revision::table
        .select((
            pull_request_cache_revision::provider_repository_id,
            pull_request_cache_revision::revision,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i64)>(&mut connection)
        .expect("pull request cache revision projection");
    assert!(cache_revision_rows.is_empty());
    covered += 1;

    let recent_rows = recent_repository::table
        .select((recent_repository::profile, recent_repository::path, recent_repository::opened_at))
        .limit(ZERO_ROWS)
        .load::<(String, String, i64)>(&mut connection)
        .expect("recent repository projection");
    assert!(recent_rows.is_empty());
    covered += 1;

    let imported_rows = recent_repository_import::table
        .select(recent_repository_import::profile)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("recent repository import projection");
    assert!(imported_rows.is_empty());
    covered += 1;

    let microvm_session_rows = microvm_sessions::table
        .select((
            microvm_sessions::session_id,
            microvm_sessions::run_id,
            microvm_sessions::run_fence,
            microvm_sessions::architecture,
            microvm_sessions::isolation_class,
            microvm_sessions::state,
            microvm_sessions::guest_digest,
            microvm_sessions::sidecar_digest,
            microvm_sessions::process_identity,
            microvm_sessions::scratch_path,
            microvm_sessions::worktree_identity,
            microvm_sessions::created_at_ms,
            microvm_sessions::updated_at_ms,
            microvm_sessions::oauth_revoked_at_ms,
        ))
        .limit(ZERO_ROWS)
        .load::<(
            String,
            String,
            i64,
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            String,
            i64,
            i64,
            Option<i64>,
        )>(&mut connection)
        .expect("microVM session projection");
    assert!(microvm_session_rows.is_empty());
    covered += 1;

    let user_layer_rows = agent_run_user_layers::table
        .select((
            agent_run_user_layers::session_id,
            agent_run_user_layers::name,
            agent_run_user_layers::sha256,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String)>(&mut connection)
        .expect("agent run user layers projection");
    assert!(user_layer_rows.is_empty());
    covered += 1;

    let microvm_residue_rows = microvm_residue::table
        .select((
            microvm_residue::session_id,
            microvm_residue::kind,
            microvm_residue::identifier,
            microvm_residue::observed_at_ms,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, i64)>(&mut connection)
        .expect("microVM residue projection");
    assert!(microvm_residue_rows.is_empty());
    covered += 1;

    agent_egress_allowed::table
        .select((
            agent_egress_allowed::run_id,
            agent_egress_allowed::sequence,
            agent_egress_allowed::host,
            agent_egress_allowed::status,
            agent_egress_allowed::elapsed_ms,
            agent_egress_allowed::observed_at_ms,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, i64, String, i32, i64, i64)>(&mut connection)
        .expect("egress allowed projection");
    covered += 1;

    agent_egress_allowed_overflow::table
        .select((agent_egress_allowed_overflow::run_id, agent_egress_allowed_overflow::count))
        .limit(ZERO_ROWS)
        .load::<(String, i64)>(&mut connection)
        .expect("egress allowed overflow projection");
    covered += 1;

    agent_egress_denials::table
        .select((
            agent_egress_denials::run_id,
            agent_egress_denials::host,
            agent_egress_denials::port,
            agent_egress_denials::reason,
            agent_egress_denials::count,
            agent_egress_denials::first_seen_at_ms,
            agent_egress_denials::last_seen_at_ms,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, i32, String, i64, i64, i64)>(&mut connection)
        .expect("egress denial projection");
    covered += 1;

    agent_egress_denial_overflow::table
        .select((agent_egress_denial_overflow::run_id, agent_egress_denial_overflow::count))
        .limit(ZERO_ROWS)
        .load::<(String, i64)>(&mut connection)
        .expect("egress overflow projection");
    covered += 1;

    agent_egress_host_approvals::table
        .select((
            agent_egress_host_approvals::repository_identity,
            agent_egress_host_approvals::host_set_digest,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String)>(&mut connection)
        .expect("egress host approval projection");
    covered += 1;

    let preview_settings_rows = preview_settings::table
        .select((
            preview_settings::repository_identity,
            preview_settings::provider_repository_id,
            preview_settings::pull_request_id,
            preview_settings::revision,
            preview_settings::schema_version,
            preview_settings::proposal_json,
            preview_settings::local_authorization_json,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, i32, String, Option<String>)>(&mut connection)
        .expect("preview settings projection");
    assert!(preview_settings_rows.is_empty());
    covered += 1;

    let preview_session_rows = preview_sessions::table
        .select((
            preview_sessions::repository_identity,
            preview_sessions::provider_repository_id,
            preview_sessions::pull_request_id,
            preview_sessions::revision,
            preview_sessions::generation,
            preview_sessions::phase,
            preview_sessions::connection,
            preview_sessions::failure,
            preview_sessions::stop_reason,
            preview_sessions::cleanup_error,
            preview_sessions::endpoint,
        ))
        .limit(ZERO_ROWS)
        .load::<(
            String,
            String,
            String,
            String,
            i64,
            String,
            String,
            Option<String>,
            Option<String>,
            i32,
            Option<String>,
        )>(&mut connection)
        .expect("preview session projection");
    assert!(preview_session_rows.is_empty());
    covered += 1;

    type PreviewMappingRow = (String, String, String, String, i64, String, String, String);
    let _: Vec<PreviewMappingRow> = preview_mapping::table
        .select((
            preview_mapping::repository_identity,
            preview_mapping::provider_repository_id,
            preview_mapping::pull_request_id,
            preview_mapping::revision,
            preview_mapping::generation,
            preview_mapping::source_prefix,
            preview_mapping::adapter_json,
            preview_mapping::changed_paths_json,
        ))
        .limit(ZERO_ROWS)
        .load(&mut connection)
        .expect("preview mapping projection");
    covered += 1;

    let _: Vec<(String, String, i32, String, i32)> = flow_definitions::table
        .select((
            flow_definitions::id,
            flow_definitions::name,
            flow_definitions::archived,
            flow_definitions::draft_json,
            flow_definitions::latest_version,
        ))
        .limit(ZERO_ROWS)
        .load(&mut connection)
        .expect("flow definitions projection");
    covered += 1;

    let _: Vec<(String, i32, String)> = flow_versions::table
        .select((flow_versions::flow_id, flow_versions::number, flow_versions::definition_json))
        .limit(ZERO_ROWS)
        .load(&mut connection)
        .expect("flow versions projection");
    covered += 1;

    let _: Vec<(Option<i64>, String, String)> = flow_simulations::table
        .select((
            flow_simulations::id,
            flow_simulations::flow_id,
            flow_simulations::simulation_json,
        ))
        .limit(ZERO_ROWS)
        .load(&mut connection)
        .expect("flow simulations projection");
    covered += 1;

    let _: Vec<(String, String, i64, i64, String)> = flow_executions::table
        .select((
            flow_executions::id,
            flow_executions::flow_id,
            flow_executions::created_at_ms,
            flow_executions::revision,
            flow_executions::execution_json,
        ))
        .limit(ZERO_ROWS)
        .load(&mut connection)
        .expect("flow executions projection");
    covered += 1;

    let _: Vec<(String, String)> = flow_execution_agent_runs::table
        .select((flow_execution_agent_runs::run_id, flow_execution_agent_runs::execution_id))
        .limit(ZERO_ROWS)
        .load(&mut connection)
        .expect("flow execution agent runs projection");
    covered += 1;

    let preview_vm_rows = preview_vm_ownership::table
        .select((
            preview_vm_ownership::repository_identity,
            preview_vm_ownership::provider_repository_id,
            preview_vm_ownership::pull_request_id,
            preview_vm_ownership::revision,
            preview_vm_ownership::generation,
            preview_vm_ownership::session_id,
            preview_vm_ownership::share_path,
            preview_vm_ownership::scratch_path,
            preview_vm_ownership::owner_process_identity,
            preview_vm_ownership::guest_liveness_json,
        ))
        .limit(ZERO_ROWS)
        .load::<(String, String, String, String, i64, String, String, String, Option<String>, String)>(
            &mut connection,
        )
        .expect("preview VM ownership projection");
    assert!(preview_vm_rows.is_empty());
    covered += 1;

    let programme_rows = programme::table
        .select(programme::id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("programme projection");
    let group_rows = programme_group::table
        .select(programme_group::id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("programme group projection");
    let pr_rows = programme_pr::table
        .select(programme_pr::id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("programme PR projection");
    let dependency_rows = programme_dependency::table
        .select(programme_dependency::programme_id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("programme dependency projection");
    let question_rows = programme_question::table
        .select(programme_question::id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("programme question projection");
    let decision_rows = programme_decision::table
        .select(programme_decision::question_id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("programme decision projection");
    let approval_rows = programme_approval::table
        .select(programme_approval::pr_id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("programme approval projection");
    let read_mark_rows = programme_read_mark::table
        .select(programme_read_mark::pr_id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("programme read mark projection");
    let window_rows = programme_build_window::table
        .select(programme_build_window::programme_id)
        .limit(ZERO_ROWS)
        .load::<String>(&mut connection)
        .expect("programme build window projection");
    let projected = [
        programme_rows,
        group_rows,
        pr_rows,
        dependency_rows,
        question_rows,
        decision_rows,
        approval_rows,
        read_mark_rows,
        window_rows,
    ];
    covered += projected.len();

    let catalogued = user_table_names(&mut connection);
    assert!(!catalogued.is_empty());
    assert!(covered > 0);
    assert_eq!(covered, catalogued.len());
    assert_eq!(covered, SQL_TABLE_NAMES.len());
}

#[test]
fn the_catalog_holds_exactly_the_named_tables() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let mut catalogued = user_table_names(&mut connection);
    catalogued.sort();
    assert!(!catalogued.is_empty());

    let mut declared: Vec<String> =
        SQL_TABLE_NAMES.iter().map(|name| (*name).to_string()).collect();
    declared.sort();

    assert_eq!(catalogued, declared);
}
