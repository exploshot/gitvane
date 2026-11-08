// Guarded by crates/store/tests/sql_schema_conformance.rs; see NGG-326.

diesel::table! {
    preview_settings (repository_identity, provider_repository_id, pull_request_id, revision) {
        repository_identity -> Text,
        provider_repository_id -> Text,
        pull_request_id -> Text,
        revision -> Text,
        schema_version -> Integer,
        proposal_json -> Text,
        local_authorization_json -> Nullable<Text>,
        proposal_layers_json -> Text,
    }
}

diesel::table! {
    preview_sessions (repository_identity, provider_repository_id, pull_request_id, revision) {
        repository_identity -> Text,
        provider_repository_id -> Text,
        pull_request_id -> Text,
        revision -> Text,
        generation -> BigInt,
        phase -> Text,
        connection -> Text,
        failure -> Nullable<Text>,
        stop_reason -> Nullable<Text>,
        cleanup_error -> Integer,
        worktree_common_path -> Nullable<Text>,
        worktree_name -> Nullable<Text>,
        worktree_path -> Nullable<Text>,
        snapshot_path -> Nullable<Text>,
        owner_process_identity -> Nullable<Text>,
        session_id -> Nullable<Text>,
        logs -> Binary,
        dropped_log_bytes -> BigInt,
        stop_requested -> Integer,
        endpoint -> Nullable<Text>,
        repository_path -> Nullable<Text>,
    }
}

diesel::table! {
    preview_mapping (repository_identity, provider_repository_id, pull_request_id, revision) {
        repository_identity -> Text,
        provider_repository_id -> Text,
        pull_request_id -> Text,
        revision -> Text,
        generation -> BigInt,
        source_prefix -> Text,
        adapter_json -> Text,
        changed_paths_json -> Text,
    }
}

diesel::table! {
    preview_vm_ownership (repository_identity, provider_repository_id, pull_request_id, revision) {
        repository_identity -> Text,
        provider_repository_id -> Text,
        pull_request_id -> Text,
        revision -> Text,
        generation -> BigInt,
        session_id -> Text,
        share_path -> Text,
        scratch_path -> Text,
        owner_process_identity -> Nullable<Text>,
        guest_liveness_json -> Text,
    }
}

diesel::table! {
    flow_definitions (id) {
        id -> Text,
        name -> Text,
        archived -> Integer,
        draft_json -> Text,
        latest_version -> Integer,
    }
}

diesel::table! {
    flow_versions (flow_id, number) {
        flow_id -> Text,
        number -> Integer,
        definition_json -> Text,
    }
}

diesel::table! {
    flow_simulations (id) {
        id -> Nullable<BigInt>,
        flow_id -> Text,
        simulation_json -> Text,
    }
}

diesel::table! {
    flow_executions (id) {
        id -> Text,
        flow_id -> Text,
        created_at_ms -> BigInt,
        revision -> BigInt,
        execution_json -> Text,
    }
}

diesel::table! {
    flow_execution_agent_runs (run_id) {
        run_id -> Text,
        execution_id -> Text,
    }
}

diesel::table! {
    mcp_approval_scope (singleton) {
        singleton -> Integer,
        scope -> Text,
    }
}

diesel::table! {
    mcp_approval_policy_digests (repository_identity) {
        repository_identity -> Text,
        active_digest -> Text,
    }
}

diesel::table! {
    mcp_approval_boundaries (repository_identity) {
        repository_identity -> Text,
        last_invalidated_approval_id -> BigInt,
    }
}

diesel::table! {
    mcp_tool_approvals (id) {
        id -> BigInt,
        scope -> Text,
        run_id -> Text,
        repository_identity -> Text,
        origin_repository_identity -> Text,
        configuration_digest -> Text,
        tool -> Text,
    }
}

diesel::table! {
    agent_run_provenance (run_id) {
        run_id -> Text,
        fence -> BigInt,
        record_json -> Text,
    }
}

diesel::table! {
    repository_configuration_legacy_keys (record_key) {
        record_key -> Text,
        original_payload -> Binary,
        upgraded_payload -> Binary,
    }
}

diesel::table! {
    agent_tool_calls (run_id, sequence) {
        run_id -> Text,
        sequence -> BigInt,
        fence -> BigInt,
        record_json -> Text,
    }
}

diesel::table! {
    mcp_server_activations (repository_identity, server_id) {
        repository_identity -> Text,
        server_id -> Text,
        definition_digest -> Text,
        active -> Bool,
        updated_at_ms -> BigInt,
    }
}

diesel::table! {
    microvm_sessions (session_id) {
        session_id -> Text,
        run_id -> Text,
        run_fence -> BigInt,
        architecture -> Text,
        isolation_class -> Text,
        state -> Text,
        guest_digest -> Text,
        sidecar_digest -> Nullable<Text>,
        process_identity -> Text,
        scratch_path -> Text,
        worktree_identity -> Text,
        created_at_ms -> BigInt,
        updated_at_ms -> BigInt,
        oauth_revoked_at_ms -> Nullable<BigInt>,
    }
}

diesel::table! {
    agent_run_user_layers (session_id) {
        session_id -> Text,
        name -> Text,
        sha256 -> Text,
    }
}

diesel::table! {
    microvm_residue (session_id, kind, identifier) {
        session_id -> Text,
        kind -> Text,
        identifier -> Text,
        observed_at_ms -> BigInt,
    }
}

diesel::table! {
    recent_repository (profile, path) {
        profile -> Text,
        path -> Text,
        opened_at -> BigInt,
    }
}

diesel::table! {
    model_account_pool_state (record_key) {
        record_key -> Nullable<Integer>,
        state_json -> Text,
    }
}

diesel::table! {
    model_pool_bindings (run_id, generation) {
        run_id -> Text,
        generation -> BigInt,
        account_id -> Text,
        model -> Nullable<Text>,
        lane -> Nullable<Text>,
        vendor -> Nullable<Text>,
        version -> Nullable<Text>,
        taken_at_ms -> Nullable<BigInt>,
        released_at_ms -> Nullable<BigInt>,
        limit_kind -> Nullable<Text>,
        limit_source -> Nullable<Text>,
        reset_kind -> Nullable<Text>,
        reset_at_ms -> Nullable<BigInt>,
    }
}

diesel::table! {
    model_pool_capacity_samples (id) {
        id -> Nullable<BigInt>,
        observed_at_ms -> BigInt,
        eligible_slots -> BigInt,
        cooling_slots -> BigInt,
    }
}

diesel::table! {
    pool_history_retention_settings (singleton) {
        singleton -> Integer,
        terminal_run_age_ms -> BigInt,
        max_terminal_runs -> BigInt,
        binding_age_ms -> Nullable<BigInt>,
        max_bindings -> Nullable<BigInt>,
        capacity_sample_limit -> BigInt,
        sweep_generation -> BigInt,
        sweep_status -> Text,
        sweep_failure_reason -> Nullable<Text>,
    }
}

diesel::table! {
    agent_runs (run_id) {
        run_id -> Text,
        run_group_id -> Text,
        repository_id -> Text,
        worktree_id -> Nullable<Text>,
        worktree_path -> Nullable<Text>,
        worktree_admin_identity -> Nullable<Text>,
        kind -> Text,
        task_ref -> Text,
        state -> Text,
        required_isolation -> Text,
        actual_isolation -> Nullable<Text>,
        attempt -> BigInt,
        revision -> BigInt,
        lease_id -> Nullable<Text>,
        lease_fence -> Nullable<BigInt>,
        owner_instance_id -> Nullable<Text>,
        disposition -> Text,
        failure_code -> Nullable<Text>,
        created_at_ms -> BigInt,
        updated_at_ms -> BigInt,
        ended_at_ms -> Nullable<BigInt>,
        input_json -> Nullable<Text>,
        source_worktree_path -> Nullable<Text>,
        waiting_reset_at_ms -> Nullable<BigInt>,
        resume_session_id -> Nullable<Text>,
        display_name -> Nullable<Text>,
        provider -> Nullable<Text>,
        ticket_ref -> Nullable<Text>,
    }
}

diesel::table! {
    agent_run_process_identity (run_id) {
        run_id -> Text,
        attempt -> BigInt,
        fence -> BigInt,
        identity_json -> Nullable<Text>,
        observed_exit -> Integer,
    }
}

diesel::table! {
    agent_run_usage (run_id) {
        run_id -> Text,
        input_tokens -> Nullable<BigInt>,
        output_tokens -> Nullable<BigInt>,
        cached_input_tokens -> Nullable<BigInt>,
        cache_creation_input_tokens -> Nullable<BigInt>,
        cost_micros_usd -> Nullable<BigInt>,
    }
}

diesel::table! {
    agent_run_steps (event_sequence) {
        event_sequence -> BigInt,
        run_id -> Text,
        sequence -> BigInt,
        attempt -> BigInt,
        revision -> BigInt,
        run_state -> Text,
        kind -> Text,
        state -> Text,
        started_at_ms -> BigInt,
        finished_at_ms -> Nullable<BigInt>,
        failure_code -> Nullable<Text>,
    }
}

diesel::table! {
    agent_artifacts (id) {
        id -> Text,
        run_id -> Text,
        step_sequence -> Nullable<BigInt>,
        kind -> Text,
        relative_path -> Text,
        sha256_hex -> Text,
        size_bytes -> BigInt,
        created_at_ms -> BigInt,
        expires_at_ms -> Nullable<BigInt>,
    }
}

diesel::table! {
    agent_egress_denials (run_id, host, port, reason) {
        run_id -> Text,
        host -> Text,
        port -> Integer,
        reason -> Text,
        count -> BigInt,
        first_seen_at_ms -> BigInt,
        last_seen_at_ms -> BigInt,
    }
}

diesel::table! {
    agent_egress_denial_overflow (run_id) {
        run_id -> Text,
        count -> BigInt,
    }
}

diesel::table! {
    agent_egress_allowed (run_id, sequence) {
        run_id -> Text,
        sequence -> BigInt,
        host -> Text,
        status -> Integer,
        elapsed_ms -> BigInt,
        observed_at_ms -> BigInt,
    }
}

diesel::table! {
    agent_egress_allowed_overflow (run_id) {
        run_id -> Text,
        count -> BigInt,
    }
}

diesel::table! {
    agent_egress_host_approvals (repository_identity, host_set_digest) {
        repository_identity -> Text,
        host_set_digest -> Text,
    }
}

diesel::table! {
    agent_run_unread_output (run_id) {
        run_id -> Text,
        state -> Text,
    }
}

diesel::table! {
    agent_run_inbox_wakes (run_id, delivery_id) {
        run_id -> Text,
        delivery_id -> Text,
        wake_revision -> BigInt,
    }
}

diesel::table! {
    bus_clock_state (singleton) {
        singleton -> Integer,
        last_seen_ms -> BigInt,
    }
}

diesel::table! {
    bus_retention_cursor (singleton) {
        singleton -> Integer,
        sent_at_ms -> BigInt,
        seq -> BigInt,
        high_water_sent_at_ms -> Nullable<BigInt>,
        high_water_seq -> Nullable<BigInt>,
        receipt_message_id -> Nullable<Text>,
        receipt_id -> Nullable<Text>,
        receipt_phase -> Nullable<Text>,
        receipt_eligible -> Integer,
    }
}

diesel::table! {
    bus_principals (id) {
        id -> Text,
        kind -> Text,
        run_id -> Nullable<Text>,
        session_id -> Nullable<Text>,
        repository_id -> Nullable<Text>,
        owner_instance -> Nullable<Text>,
        owner_fence -> BigInt,
        created_at_ms -> BigInt,
        retired_at_ms -> Nullable<BigInt>,
    }
}

diesel::table! {
    bus_mailboxes (principal_id) {
        principal_id -> Text,
        mode -> Text,
        pending_cap -> BigInt,
        changed_at_ms -> BigInt,
        revision -> BigInt,
    }
}

diesel::table! {
    bus_grants (sender_id, recipient_id, scope_kind, scope_id) {
        sender_id -> Text,
        recipient_id -> Text,
        scope_kind -> Text,
        scope_id -> Text,
        expires_at_ms -> Nullable<BigInt>,
    }
}

diesel::table! {
    bus_threads (id) {
        id -> Text,
        kind -> Text,
        repository_id -> Nullable<Text>,
        review_ref -> Nullable<Text>,
        created_at_ms -> BigInt,
        closed_at_ms -> Nullable<BigInt>,
    }
}

diesel::table! {
    bus_messages (seq) {
        seq -> BigInt,
        id -> Text,
        thread_id -> Text,
        sender_id -> Text,
        provenance -> Text,
        kind -> Text,
        body -> Text,
        body_digest -> Text,
        idempotency_key -> Text,
        parent_message_id -> Nullable<Text>,
        hop_count -> BigInt,
        sent_at_ms -> BigInt,
    }
}

diesel::table! {
    bus_deliveries (id) {
        id -> Text,
        message_id -> Text,
        message_seq -> BigInt,
        recipient_id -> Text,
        state -> Text,
        attempts -> BigInt,
        claim_generation -> BigInt,
        lease_owner -> Nullable<Text>,
        lease_fence -> Nullable<BigInt>,
        claimed_at_ms -> Nullable<BigInt>,
        leased_until_ms -> Nullable<BigInt>,
        acked_at_ms -> Nullable<BigInt>,
        refusal_reason -> Nullable<Text>,
    }
}

diesel::joinable!(bus_mailboxes -> bus_principals (principal_id));
diesel::joinable!(bus_grants -> bus_principals (sender_id));
diesel::joinable!(bus_principals -> agent_runs (run_id));
diesel::joinable!(bus_messages -> bus_principals (sender_id));
diesel::joinable!(bus_messages -> bus_threads (thread_id));
diesel::joinable!(bus_deliveries -> bus_principals (recipient_id));
diesel::joinable!(agent_run_inbox_wakes -> agent_runs (run_id));
diesel::joinable!(agent_run_inbox_wakes -> bus_deliveries (delivery_id));

diesel::table! {
    recent_repository_import (profile) {
        profile -> Text,
    }
}

diesel::table! {
    dropped_entity_change (id) {
        id -> BigInt,
        repository_identity -> Text,
        stack_id -> Text,
        operation_id -> Text,
        branch_name -> Text,
        entity_kind -> Text,
        qualified_name -> Text,
        file_path -> Text,
        trunk_commit_oid -> Text,
        resolved_commit_oid -> Text,
        content_sha256 -> Text,
        dropped_text -> Text,
        state -> Text,
        recorded_at_unix_ms -> BigInt,
        reviewed_at_unix_ms -> Nullable<BigInt>,
    }
}

diesel::table! {
    local_check_definitions (repository_identity, name) {
        repository_identity -> Text,
        name -> Text,
        program -> Text,
        args_json -> Text,
        timeout_secs -> BigInt,
    }
}

diesel::table! {
    stack_recorded_resolution (repository_identity, ancestor_tree_oid, ours_tree_oid, theirs_tree_oid) {
        repository_identity -> Text,
        ancestor_tree_oid -> Text,
        ours_tree_oid -> Text,
        theirs_tree_oid -> Text,
        resolved_tree_oid -> Text,
    }
}

diesel::table! {
    local_check_runs (repository_identity, local_pull_request_id, head_oid, started_at) {
        repository_identity -> Text,
        local_pull_request_id -> Text,
        head_oid -> Text,
        started_at -> BigInt,
        finished_at -> BigInt,
        run_json -> Text,
    }
}

diesel::table! {
    advisory_corpus_pointer (singleton) {
        singleton -> Integer,
        corpus_path -> Text,
        advisory_source -> Text,
        bundle_revision_sha256 -> Nullable<Text>,
        fetched_at -> Nullable<BigInt>,
        freshness -> Text,
        occupied_bytes -> BigInt,
        budget_bytes -> BigInt,
        record_count -> BigInt,
    }
}

diesel::table! {
    dependency_analysis_provenance (repository_identity, head_oid, ecosystem) {
        repository_identity -> Text,
        head_oid -> Text,
        ecosystem -> Text,
        schema_version -> Integer,
        advisory_source -> Text,
        bundle_revision_sha256 -> Nullable<Text>,
        fetched_at -> Nullable<BigInt>,
        freshness -> Text,
        analyzed_at -> BigInt,
    }
}

diesel::table! {
    durable_account_registry (record_key) {
        record_key -> Text,
        payload -> Binary,
    }
}

diesel::table! {
    durable_app_settings (record_key) {
        record_key -> Text,
        payload -> Binary,
    }
}

diesel::table! {
    local_task_launch_profile (singleton) {
        singleton -> Integer,
        version -> Integer,
        payload -> Binary,
    }
}

diesel::table! {
    durable_authorized_repositories (grantee, record_key) {
        grantee -> Text,
        record_key -> Text,
        payload -> Binary,
    }
}

diesel::table! {
    durable_import_completion (singleton) {
        singleton -> Integer,
        migration_id -> Text,
        source_path -> Text,
        source_version -> Integer,
        imported_counts -> Text,
    }
}

diesel::table! {
    durable_provider_profiles (record_key) {
        record_key -> Text,
        payload -> Binary,
    }
}

diesel::table! {
    durable_remote_deployment_consent (grantee, record_key) {
        grantee -> Text,
        record_key -> Text,
        payload -> Binary,
    }
}

diesel::table! {
    durable_repository_configuration (record_key) {
        record_key -> Text,
        payload -> Binary,
    }
}

diesel::table! {
    durable_tracker_bindings (record_key) {
        record_key -> Text,
        payload -> Binary,
    }
}

diesel::table! {
    durable_tracker_connections (record_key) {
        record_key -> Text,
        payload -> Binary,
    }
}

diesel::table! {
    durable_workspace_session (record_key) {
        record_key -> Text,
        payload -> Binary,
    }
}

diesel::table! {
    durable_worktree_view_state (record_key) {
        record_key -> Text,
        payload -> Binary,
    }
}

diesel::table! {
    conditional_request_validator (account_scope, request_key) {
        account_scope -> Text,
        request_key -> Text,
        etag -> Nullable<Text>,
        last_modified -> Nullable<Text>,
        stored_at -> BigInt,
    }
}

diesel::table! {
    draft_comment (id) {
        id -> Text,
        review_draft_id -> Text,
        path -> Text,
        side -> Text,
        line_start -> Integer,
        line_end -> Integer,
        context_hash -> Text,
        body -> Text,
        anchor_head_oid -> Text,
        anchor_state -> Text,
        updated_at -> BigInt,
    }
}

diesel::table! {
    pr_inbox_last_used_filter (slot) {
        slot -> Integer,
        bucket -> Text,
        validated_filter_json -> Nullable<Text>,
        include_drafts -> Bool,
        saved_filter_id -> Nullable<Text>,
        updated_at -> BigInt,
    }
}

diesel::table! {
    provider_account (id) {
        id -> Text,
        provider_kind -> Text,
        deployment -> Text,
        host -> Text,
        origin -> Text,
        remote_account_id -> Text,
        credential_reference -> Text,
        login -> Nullable<Text>,
    }
}

diesel::table! {
    provider_account_team (provider_account_id, organization_login, team_slug) {
        provider_account_id -> Text,
        organization_login -> Text,
        team_slug -> Text,
    }
}

diesel::table! {
    provider_account_team_refresh (provider_account_id) {
        provider_account_id -> Text,
        refreshed_at -> BigInt,
    }
}

diesel::table! {
    provider_repository (id) {
        id -> Text,
        provider_account_id -> Text,
        remote_repository_id -> Text,
        display_name -> Text,
        full_path -> Text,
        superseded -> Bool,
    }
}

diesel::table! {
    pull_request (id) {
        id -> Text,
        provider_repository_id -> Text,
        remote_pull_request_id -> Text,
        number -> Integer,
        title -> Text,
        state -> Text,
        head_oid -> Text,
        fetched_at -> BigInt,
        base_oid -> Nullable<Text>,
        author -> Nullable<Text>,
        labels_json -> Nullable<Text>,
        review_decision -> Nullable<Text>,
        provider_updated_at -> Nullable<BigInt>,
        assignees_json -> Nullable<Text>,
        ci_status -> Nullable<Text>,
        has_conflict -> Nullable<Bool>,
        is_stacked -> Nullable<Bool>,
        additions -> Nullable<BigInt>,
        deletions -> Nullable<BigInt>,
        changes_count -> Nullable<BigInt>,
        facts_refreshed_at -> Nullable<BigInt>,
        head_ref_name -> Nullable<Text>,
        base_ref_name -> Nullable<Text>,
        provider_is_stacked -> Nullable<Bool>,
        change_size_head_oid -> Nullable<Text>,
        change_size_base_oid -> Nullable<Text>,
        conflict_attempt_head_oid -> Nullable<Text>,
        conflict_retry_after -> Nullable<BigInt>,
        conflict_target_oid -> Nullable<Text>,
        change_size_status -> Nullable<Text>,
        display_json -> Nullable<Text>,
        created_at -> Nullable<BigInt>,
        closed_at -> Nullable<BigInt>,
        first_review_at -> Nullable<BigInt>,
        review_rounds -> Nullable<BigInt>,
    }
}

diesel::table! {
    pull_request_review_comparison (pull_request_id) {
        pull_request_id -> Text,
        provider_account_id -> Text,
        provider_repository_id -> Text,
        target_provider_repository_id -> Text,
        target_ref -> Text,
        target_tip_oid -> Text,
        head_oid -> Text,
        effective_base_oid -> Text,
        reconciliation_digest -> Text,
        candidate_metadata -> Text,
        captured_at -> BigInt,
    }
}

diesel::table! {
    pull_request_review_publication_state (pull_request_id) {
        pull_request_id -> Text,
        lifetime_epoch -> BigInt,
        publication_generation -> BigInt,
        projection_generation -> BigInt,
    }
}

diesel::table! {
    pull_request_inbox_entry (provider_account_id, bucket, pull_request_id) {
        provider_account_id -> Text,
        bucket -> Text,
        pull_request_id -> Text,
        is_draft -> Bool,
        sweep_generation -> BigInt,
    }
}

diesel::table! {
    pull_request_inbox_state (provider_account_id, bucket) {
        provider_account_id -> Text,
        bucket -> Text,
        sweep_generation -> BigInt,
        status -> Text,
        failure -> Nullable<Text>,
        last_attempt_at -> BigInt,
        last_complete_at -> Nullable<BigInt>,
        failure_code -> Nullable<Text>,
        failure_status -> Nullable<Integer>,
        failure_message -> Nullable<Text>,
    }
}

diesel::table! {
    pull_request_reviewer (pull_request_id, reviewer_kind, reviewer_login) {
        pull_request_id -> Text,
        reviewer_kind -> Text,
        reviewer_login -> Text,
        review_state -> Text,
    }
}

diesel::table! {
    pull_request_cache_revision (provider_repository_id) {
        provider_repository_id -> Text,
        revision -> BigInt,
    }
}

diesel::table! {
    stack_revision (repository_identity) {
        repository_identity -> Text,
        revision -> BigInt,
    }
}

diesel::table! {
    pull_request_sync_state (provider_repository_id) {
        provider_repository_id -> Text,
        generation -> BigInt,
        revision -> BigInt,
        status -> Text,
        next_cursor -> Nullable<Text>,
        last_attempt_at -> BigInt,
        last_page_at -> Nullable<BigInt>,
        last_complete_at -> Nullable<BigInt>,
        failure -> Nullable<Text>,
        failure_code -> Nullable<Text>,
        failure_status -> Nullable<Integer>,
        failure_message -> Nullable<Text>,
        fact_refresh_pending -> Bool,
    }
}

diesel::table! {
    repository (id) {
        id -> Text,
        canonical_git_dir -> Text,
        display_name -> Text,
        last_opened_at -> BigInt,
        pinned_rank -> Nullable<Integer>,
    }
}

diesel::table! {
    repository_provider_link (id) {
        id -> Text,
        local_repository_id -> Text,
        provider_repository_id -> Text,
        updated_at -> BigInt,
    }
}

diesel::table! {
    repository_command_options (repository_identity) {
        repository_identity -> Text,
        fetch_remote -> Nullable<Text>,
        fetch_prune -> Bool,
        fetch_tags -> Bool,
        pull_policy -> Text,
        push_remote -> Nullable<Text>,
    }
}

diesel::table! {
    repository_settings (repository_identity) {
        repository_identity -> Text,
        structural_merge_enabled -> Bool,
        os_sandbox_agents_enabled -> Bool,
    }
}

diesel::table! {
    review_draft (id) {
        id -> Text,
        pull_request_id -> Text,
        local_repository_id -> Text,
        worktree_id -> Nullable<Text>,
        base_oid -> Text,
        head_oid -> Text,
        state -> Text,
        verdict -> Text,
        body -> Text,
        updated_at -> BigInt,
        submission_started_at -> Nullable<BigInt>,
    }
}

diesel::table! {
    local_pull_request_projection (generation) {
        generation -> BigInt,
        repository_identity -> Text,
        local_pull_request_id -> Text,
        title -> Text,
        state -> Text,
        base_oid -> Text,
        head_oid -> Text,
        revision -> BigInt,
        revision_oid -> Text,
        projected_at -> BigInt,
    }
}

diesel::table! {
    local_agent_review_reports (run_id) {
        run_id -> Text,
        repository_identity -> Text,
        local_pull_request_id -> Text,
        source_revision_oid -> Text,
        dependency_audit -> Text,
        api_audit -> Text,
        created_at_ms -> BigInt,
        expires_at_ms -> BigInt,
    }
}

diesel::table! {
    local_agent_review_suggestions (id) {
        id -> Text,
        run_id -> Text,
        file_path -> Text,
        side -> Text,
        line -> BigInt,
        body -> Text,
        replacement -> Nullable<Text>,
        state -> Text,
    }
}

diesel::table! {
    conflict_agent_drafts (run_id) {
        run_id -> Text,
        rowid -> BigInt,
        repository_identity -> Text,
        operation_id -> Text,
        branch_name -> Text,
        bundle_json -> Text,
        proposal_json -> Nullable<Text>,
        state -> Text,
    }
}

diesel::table! {
    review_analysis (id) {
        id -> Text,
        provider_account_id -> Text,
        provider_repository_id -> Text,
        pull_request_id -> Text,
        effective_base_oid -> Text,
        head_oid -> Text,
        schema_version -> Text,
        is_valid -> Bool,
        payload -> Binary,
        payload_bytes -> Integer,
        reconciliation_digest -> Text,
        candidate_metadata -> Text,
        saved_at -> BigInt,
        invalidated_at -> Nullable<BigInt>,
        generation -> Text,
        order_rule_digest -> Text,
    }
}

diesel::table! {
    review_analysis_chunk (review_analysis_id, ordinal) {
        review_analysis_id -> Text,
        ordinal -> Integer,
        stack_id -> Text,
        payload -> Binary,
        payload_bytes -> Integer,
    }
}

diesel::table! {
    review_analysis_file_index (review_analysis_id, file_id) {
        review_analysis_id -> Text,
        file_id -> Text,
        ordinal -> Integer,
    }
}

diesel::table! {
    review_analysis_sections (review_analysis_id, section_node_id) {
        review_analysis_id -> Text,
        section_node_id -> Text,
        file_id -> Text,
        ordinal -> Integer,
    }
}

diesel::table! {
    review_analysis_configured_teammate (provider_account_id, login) {
        provider_account_id -> Text,
        login -> Text,
    }
}

diesel::table! {
    review_mark (provider_account_id, provider_repository_id, pull_request_id, head_oid, node_kind, file_id, section_id) {
        provider_account_id -> Text,
        provider_repository_id -> Text,
        pull_request_id -> Text,
        head_oid -> Text,
        node_kind -> Text,
        file_id -> Text,
        section_id -> Text,
        content_anchor -> Nullable<Text>,
    }
}

diesel::table! {
    review_mark_head (provider_account_id, provider_repository_id, pull_request_id) {
        provider_account_id -> Text,
        provider_repository_id -> Text,
        pull_request_id -> Text,
        current_head_oid -> Text,
        previous_head_oid -> Nullable<Text>,
    }
}

diesel::table! {
    review_analysis_node_expansion (id) {
        id -> BigInt,
        review_analysis_id -> Text,
        node_kind -> Text,
        file_id -> Text,
        section_id -> Nullable<Text>,
    }
}

diesel::table! {
    review_analysis_settings (provider_account_id) {
        provider_account_id -> Text,
        density -> Text,
    }
}

diesel::table! {
    saved_pr_inbox_filter (id) {
        id -> Text,
        name -> Text,
        validated_filter_json -> Nullable<Text>,
        include_drafts -> Bool,
        sort_order -> Integer,
        updated_at -> BigInt,
    }
}

diesel::table! {
    saved_pr_view (id) {
        id -> Text,
        provider_account_id -> Nullable<Text>,
        name -> Text,
        validated_filter_json -> Text,
        sort_order -> Integer,
        updated_at -> BigInt,
    }
}

diesel::table! {
    saved_pr_view_preset_seed (provider_account_id) {
        provider_account_id -> Text,
        seeded_at -> BigInt,
    }
}

diesel::table! {
    stack (id) {
        id -> Text,
        repository_identity -> Text,
        trunk_branch -> Text,
        schema_version -> Integer,
        provenance -> Text,
        discovered_provider -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
        display_name -> Nullable<Text>,
    }
}

diesel::table! {
    stack_edge (stack_id, child_branch, parent_branch) {
        stack_id -> Text,
        child_branch -> Text,
        parent_branch -> Text,
        fork_oid -> Text,
        is_primary -> Bool,
    }
}

diesel::table! {
    stack_frozen_branch (stack_id, branch_name) {
        stack_id -> Text,
        branch_name -> Text,
    }
}

diesel::table! {
    stack_import (stack_id) {
        stack_id -> Text,
        tool -> Text,
        location -> Text,
        detected_format -> Text,
        detected_version -> Text,
        imported_snapshot_digest -> Text,
        imported_at -> BigInt,
    }
}

diesel::table! {
    stack_native_chain_override (stack_id, fork_branch) {
        stack_id -> Text,
        fork_branch -> Text,
        native_child_branch -> Text,
    }
}

diesel::table! {
    stack_node (stack_id, branch_name) {
        stack_id -> Text,
        branch_name -> Text,
        tip_oid -> Text,
    }
}

diesel::table! {
    stack_operation (id) {
        id -> Text,
        stack_id -> Text,
        repository_identity -> Text,
        kind -> Text,
        state -> Text,
        paused_json -> Nullable<Text>,
        failure_detail -> Nullable<Text>,
        created_at -> BigInt,
        updated_at -> BigInt,
        merge_base_collapse_json -> Nullable<Text>,
    }
}

diesel::table! {
    stack_operation_step (operation_id, ordinal) {
        operation_id -> Text,
        ordinal -> Integer,
        branch_name -> Text,
        action_json -> Text,
        state -> Text,
        resolution -> Nullable<Text>,
        action_version -> Integer,
        resolution_engine_version -> Nullable<BigInt>,
        resolution_provenance -> Nullable<Text>,
    }
}

diesel::table! {
    stack_operation_restore_edge (operation_id, child_branch, parent_branch) {
        operation_id -> Text,
        child_branch -> Text,
        parent_branch -> Text,
        fork_oid -> Text,
        is_primary -> Bool,
    }
}

diesel::table! {
    stack_provider_binding (stack_id, branch_name) {
        stack_id -> Text,
        branch_name -> Text,
        provider -> Text,
        account_id -> Text,
        remote_repository_id -> Text,
        change_request_number -> BigInt,
        last_seen_head_oid -> Text,
        target_branch -> Text,
        state -> Text,
        source_repository_id -> Nullable<Text>,
    }
}

diesel::table! {
    worktree (id) {
        id -> Text,
        repository_id -> Text,
        last_known_path -> Text,
        last_seen_at -> BigInt,
        presence -> Text,
    }
}

diesel::joinable!(flow_versions -> flow_definitions (flow_id));
diesel::joinable!(flow_simulations -> flow_definitions (flow_id));
diesel::joinable!(draft_comment -> review_draft (review_draft_id));
diesel::joinable!(local_agent_review_suggestions -> local_agent_review_reports (run_id));
diesel::joinable!(pr_inbox_last_used_filter -> saved_pr_inbox_filter (saved_filter_id));
diesel::joinable!(provider_account_team -> provider_account (provider_account_id));
diesel::joinable!(provider_account_team_refresh -> provider_account (provider_account_id));
diesel::joinable!(provider_repository -> provider_account (provider_account_id));
diesel::joinable!(pull_request -> provider_repository (provider_repository_id));
diesel::joinable!(pull_request_cache_revision -> provider_repository (provider_repository_id));
diesel::joinable!(pull_request_review_comparison -> provider_account (provider_account_id));
diesel::joinable!(pull_request_review_comparison -> provider_repository (provider_repository_id));
diesel::joinable!(pull_request_review_comparison -> pull_request (pull_request_id));
diesel::joinable!(pull_request_inbox_entry -> provider_account (provider_account_id));
diesel::joinable!(pull_request_inbox_entry -> pull_request (pull_request_id));
diesel::joinable!(pull_request_inbox_state -> provider_account (provider_account_id));
diesel::joinable!(pull_request_reviewer -> pull_request (pull_request_id));
diesel::joinable!(pull_request_sync_state -> provider_repository (provider_repository_id));
diesel::joinable!(repository_provider_link -> repository (local_repository_id));
diesel::joinable!(repository_provider_link -> provider_repository (provider_repository_id));
diesel::joinable!(review_draft -> pull_request (pull_request_id));
diesel::joinable!(review_draft -> repository (local_repository_id));
diesel::joinable!(review_draft -> worktree (worktree_id));
diesel::joinable!(review_analysis -> provider_account (provider_account_id));
diesel::joinable!(review_analysis -> provider_repository (provider_repository_id));
diesel::joinable!(review_analysis -> pull_request (pull_request_id));
diesel::joinable!(review_analysis_chunk -> review_analysis (review_analysis_id));
diesel::joinable!(review_analysis_file_index -> review_analysis (review_analysis_id));
diesel::joinable!(review_analysis_sections -> review_analysis (review_analysis_id));
diesel::joinable!(review_analysis_configured_teammate -> provider_account (provider_account_id));
diesel::joinable!(review_analysis_node_expansion -> review_analysis (review_analysis_id));
diesel::joinable!(review_analysis_settings -> provider_account (provider_account_id));
diesel::joinable!(saved_pr_view -> provider_account (provider_account_id));
diesel::joinable!(saved_pr_view_preset_seed -> provider_account (provider_account_id));
diesel::joinable!(stack_import -> stack (stack_id));
diesel::joinable!(stack_node -> stack (stack_id));
diesel::joinable!(stack_operation_restore_edge -> stack_operation (operation_id));
diesel::joinable!(stack_operation_step -> stack_operation (operation_id));
diesel::joinable!(worktree -> repository (repository_id));
diesel::joinable!(flow_executions -> flow_definitions (flow_id));
diesel::joinable!(flow_execution_agent_runs -> flow_executions (execution_id));
diesel::joinable!(agent_run_steps -> agent_runs (run_id));
diesel::joinable!(agent_run_process_identity -> agent_runs (run_id));
diesel::joinable!(agent_run_usage -> agent_runs (run_id));
diesel::joinable!(agent_artifacts -> agent_runs (run_id));
diesel::joinable!(agent_egress_denials -> agent_runs (run_id));
diesel::joinable!(agent_egress_denial_overflow -> agent_runs (run_id));
diesel::joinable!(agent_egress_allowed -> agent_runs (run_id));
diesel::joinable!(agent_egress_allowed_overflow -> agent_runs (run_id));
diesel::joinable!(agent_run_provenance -> agent_runs (run_id));
diesel::joinable!(agent_tool_calls -> agent_runs (run_id));
diesel::joinable!(agent_run_unread_output -> agent_runs (run_id));
diesel::joinable!(microvm_sessions -> agent_runs (run_id));
diesel::joinable!(agent_run_user_layers -> microvm_sessions (session_id));
diesel::joinable!(microvm_residue -> microvm_sessions (session_id));

diesel::joinable!(review_mark -> provider_account (provider_account_id));
diesel::joinable!(review_mark -> provider_repository (provider_repository_id));
diesel::joinable!(review_mark -> pull_request (pull_request_id));
diesel::joinable!(review_mark_head -> provider_account (provider_account_id));
diesel::joinable!(review_mark_head -> provider_repository (provider_repository_id));
diesel::joinable!(review_mark_head -> pull_request (pull_request_id));

diesel::table! {
    multiplan (id) {
        id -> Text,
        title -> Text,
        revision -> BigInt,
        content_hash -> Text,
        repository_ids_json -> Text,
        created_at_ms -> BigInt,
        updated_at_ms -> BigInt,
        agent_questions_enabled -> Integer,
    }
}

diesel::table! {
    multiplan_group (id) {
        id -> Text,
        multiplan_id -> Text,
        label -> Text,
        sort_order -> BigInt,
    }
}

diesel::table! {
    multiplan_pr (id) {
        id -> Text,
        multiplan_id -> Text,
        key -> Text,
        provider_account_id -> Nullable<Text>,
        repository_remote_id -> Nullable<Text>,
        remote_pull_request_id -> Nullable<Text>,
        local_branch_ref -> Nullable<Text>,
        repository_id -> Text,
        group_id -> Text,
        title -> Text,
        stack_id -> Nullable<Text>,
        stack_position -> Nullable<BigInt>,
        status -> Text,
        ci -> Text,
        content_hash -> Text,
        steps_json -> Text,
        verify_checks_json -> Text,
        size -> Text,
        estimated_minutes -> Nullable<BigInt>,
        updated_at_ms -> BigInt,
    }
}

diesel::table! {
    multiplan_dependency (multiplan_id, from_pr_id, to_pr_id, kind) {
        multiplan_id -> Text,
        from_pr_id -> Text,
        to_pr_id -> Text,
        kind -> Text,
        evidence -> Nullable<Text>,
        id -> Text,
    }
}

diesel::table! {
    multiplan_question (id) {
        id -> Text,
        multiplan_id -> Text,
        pr_id -> Nullable<Text>,
        prompt -> Text,
        options_json -> Text,
        recommended_option_id -> Nullable<Text>,
        recommendation_note -> Nullable<Text>,
        required -> Integer,
        content_hash -> Text,
        source -> Text,
        rule_id -> Nullable<Text>,
        state -> Text,
    }
}

diesel::table! {
    multiplan_decision (question_id) {
        question_id -> Text,
        option_id -> Text,
        note -> Nullable<Text>,
        answered_by -> Text,
        answered_at_ms -> BigInt,
        question_content_hash -> Text,
    }
}

diesel::table! {
    multiplan_approval (pr_id) {
        pr_id -> Text,
        approved_content_hash -> Text,
        approved_by -> Text,
        approved_at_ms -> BigInt,
        decisions_json -> Text,
    }
}

diesel::table! {
    multiplan_read_mark (pr_id, read_by) {
        pr_id -> Text,
        read_content_hash -> Text,
        read_by -> Text,
        read_at_ms -> BigInt,
    }
}

diesel::table! {
    multiplan_build_window (multiplan_id) {
        multiplan_id -> Text,
        zone -> Text,
        local_start -> Text,
        local_end -> Nullable<Text>,
        days_json -> Text,
        enabled -> Integer,
    }
}

diesel::joinable!(multiplan_group -> multiplan (multiplan_id));
diesel::joinable!(multiplan_pr -> multiplan (multiplan_id));
diesel::joinable!(multiplan_pr -> multiplan_group (group_id));
diesel::joinable!(multiplan_dependency -> multiplan (multiplan_id));
diesel::joinable!(multiplan_question -> multiplan (multiplan_id));
diesel::joinable!(multiplan_question -> multiplan_pr (pr_id));
diesel::joinable!(multiplan_decision -> multiplan_question (question_id));
diesel::joinable!(multiplan_approval -> multiplan_pr (pr_id));
diesel::joinable!(multiplan_read_mark -> multiplan_pr (pr_id));
diesel::joinable!(multiplan_build_window -> multiplan (multiplan_id));

diesel::allow_tables_to_appear_in_same_query!(
    multiplan,
    multiplan_group,
    multiplan_pr,
    multiplan_dependency,
    multiplan_question,
    multiplan_decision,
    multiplan_approval,
    multiplan_read_mark,
    multiplan_build_window,
    preview_settings,
    preview_sessions,
    preview_mapping,
    preview_vm_ownership,
    flow_definitions,
    flow_versions,
    flow_simulations,
    flow_executions,
    flow_execution_agent_runs,
    repository_configuration_legacy_keys,
    mcp_approval_scope,
    mcp_approval_policy_digests,
    mcp_approval_boundaries,
    mcp_tool_approvals,
    agent_runs,
    agent_run_process_identity,
    agent_run_usage,
    model_account_pool_state,
    model_pool_bindings,
    model_pool_capacity_samples,
    pool_history_retention_settings,
    agent_run_steps,
    agent_artifacts,
    agent_egress_denials,
    agent_egress_denial_overflow,
    agent_egress_allowed,
    agent_egress_allowed_overflow,
    agent_egress_host_approvals,
    agent_run_provenance,
    agent_tool_calls,
    mcp_server_activations,
    agent_run_unread_output,
    agent_run_inbox_wakes,
    bus_clock_state,
    bus_retention_cursor,
    bus_principals,
    bus_mailboxes,
    bus_grants,
    bus_threads,
    bus_messages,
    bus_deliveries,
    microvm_sessions,
    agent_run_user_layers,
    microvm_residue,
    recent_repository,
    recent_repository_import,
    dropped_entity_change,
    stack_recorded_resolution,
    local_check_definitions,
    local_check_runs,
    advisory_corpus_pointer,
    dependency_analysis_provenance,
    durable_account_registry,
    durable_app_settings,
    local_task_launch_profile,
    durable_authorized_repositories,
    durable_import_completion,
    durable_provider_profiles,
    durable_remote_deployment_consent,
    durable_repository_configuration,
    durable_tracker_bindings,
    durable_tracker_connections,
    durable_workspace_session,
    durable_worktree_view_state,
    conditional_request_validator,
    draft_comment,
    pr_inbox_last_used_filter,
    provider_account,
    provider_account_team,
    provider_account_team_refresh,
    provider_repository,
    pull_request,
    pull_request_cache_revision,
    stack_revision,
    pull_request_review_comparison,
    pull_request_review_publication_state,
    pull_request_inbox_entry,
    pull_request_inbox_state,
    pull_request_reviewer,
    pull_request_sync_state,
    repository,
    repository_provider_link,
    repository_command_options,
    repository_settings,
    review_draft,
    local_pull_request_projection,
    local_agent_review_reports,
    local_agent_review_suggestions,
    conflict_agent_drafts,
    review_analysis,
    review_analysis_chunk,
    review_analysis_file_index,
    review_analysis_sections,
    review_analysis_configured_teammate,
    review_analysis_node_expansion,
    review_analysis_settings,
    review_mark,
    review_mark_head,
    saved_pr_inbox_filter,
    saved_pr_view,
    saved_pr_view_preset_seed,
    stack,
    stack_edge,
    stack_frozen_branch,
    stack_import,
    stack_native_chain_override,
    stack_node,
    stack_operation,
    stack_operation_restore_edge,
    stack_operation_step,
    stack_provider_binding,
    worktree,
);
