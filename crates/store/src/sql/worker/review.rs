use super::*;

impl SqlStore {
    pub async fn insert_dropped_entity_changes(
        &self,
        records: Vec<NewDroppedEntityChange>,
    ) -> Result<()> {
        self.write_engine(payload_bytes_of(&records)?, move |engine| {
            StackGroup::new(engine).insert_dropped_entity_changes(&records)
        })
        .await
    }

    pub async fn commit_dropped_entity_changes_for_operation(
        &self,
        repository_identity: String,
        operation_id: String,
    ) -> Result<()> {
        self.write_engine(
            payload_bytes_of(&(&repository_identity, &operation_id))?,
            move |engine| {
                StackGroup::new(engine)
                    .commit_dropped_entity_changes(&repository_identity, &operation_id)
            },
        )
        .await
    }

    pub async fn delete_dropped_entity_changes_for_operation(
        &self,
        repository_identity: String,
        operation_id: String,
    ) -> Result<()> {
        self.write_engine(
            payload_bytes_of(&(&repository_identity, &operation_id))?,
            move |engine| {
                StackGroup::new(engine).delete_pending_dropped_entity_changes(
                    &repository_identity,
                    &operation_id,
                    None,
                )
            },
        )
        .await
    }

    pub async fn delete_dropped_entity_changes_for_branch(
        &self,
        repository_identity: String,
        operation_id: String,
        branch_name: String,
    ) -> Result<()> {
        self.write_engine(
            payload_bytes_of(&(&repository_identity, &operation_id, &branch_name))?,
            move |engine| {
                StackGroup::new(engine).delete_pending_dropped_entity_changes(
                    &repository_identity,
                    &operation_id,
                    Some(&branch_name),
                )
            },
        )
        .await
    }

    pub async fn list_dropped_entity_changes(
        &self,
        repository_identity: String,
        stack_id: String,
    ) -> Result<Vec<DroppedEntityChange>> {
        self.read_engine(move |engine| {
            StackGroup::new(engine).list_dropped_entity_changes(&repository_identity, &stack_id)
        })
        .await
    }

    pub async fn mark_dropped_entity_change_reviewed(
        &self,
        repository_identity: String,
        stack_id: String,
        id: i64,
        reviewed_at_unix_ms: i64,
    ) -> Result<bool> {
        self.write_engine(payload_bytes_of(&(&repository_identity, &stack_id))?, move |engine| {
            StackGroup::new(engine).mark_dropped_entity_change_reviewed(
                &repository_identity,
                &stack_id,
                id,
                reviewed_at_unix_ms,
            )
        })
        .await
    }

    pub async fn list_local_check_definitions(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<LocalCheckDefinition>> {
        self.read_engine(move |engine| {
            local_checks::list_local_check_definitions(engine, &repository_identity)
        })
        .await
    }

    pub async fn put_local_check_definition(
        &self,
        repository_identity: LocalRepositoryIdentity,
        definition: LocalCheckDefinition,
    ) -> Result<()> {
        self.write_engine(payload_bytes_of(&definition)?, move |engine| {
            local_checks::put_local_check_definition(engine, &repository_identity, &definition)
        })
        .await
    }

    pub async fn remove_local_check_definition(
        &self,
        repository_identity: LocalRepositoryIdentity,
        name: String,
    ) -> Result<bool> {
        self.write_engine(payload_bytes_of(&name)?, move |engine| {
            local_checks::remove_local_check_definition(engine, &repository_identity, &name)
        })
        .await
    }

    pub async fn record_local_check_run(
        &self,
        repository_identity: LocalRepositoryIdentity,
        pull_request_id: LocalPullRequestId,
        run: LocalCheckRun,
    ) -> Result<()> {
        self.write_engine(payload_bytes_of(&run)?, move |engine| {
            local_checks::record_local_check_run(
                engine,
                &repository_identity,
                &pull_request_id,
                &run,
            )
        })
        .await
    }

    pub async fn latest_local_check_run(
        &self,
        repository_identity: LocalRepositoryIdentity,
        pull_request_id: LocalPullRequestId,
        head_oid: LocalCommitOid,
    ) -> Result<Option<LocalCheckRun>> {
        self.read_engine(move |engine| {
            local_checks::latest_local_check_run(
                engine,
                &repository_identity,
                &pull_request_id,
                &head_oid,
            )
        })
        .await
    }

    pub async fn latest_local_check_verdict(
        &self,
        repository_identity: LocalRepositoryIdentity,
        pull_request_id: LocalPullRequestId,
        head_oid: LocalCommitOid,
    ) -> Result<LocalCheckVerdict> {
        self.read_engine(move |engine| {
            local_checks::latest_local_check_verdict(
                engine,
                &repository_identity,
                &pull_request_id,
                &head_oid,
            )
        })
        .await
    }

    pub async fn upsert_local_pull_request_projection(
        &self,
        projection: LocalPullRequestProjectionRecord,
    ) -> Result<()> {
        local_pull_request_projection::upsert_local_pull_request_projection(self, &projection)
    }

    pub async fn upsert_local_pull_request_projection_if_unchanged(
        &self,
        projection: LocalPullRequestProjectionRecord,
        expected: Option<LocalPullRequestProjectionRecord>,
    ) -> Result<bool> {
        local_pull_request_projection::upsert_local_pull_request_projection_if_unchanged(
            self,
            &projection,
            expected.as_ref(),
        )
    }

    pub async fn get_local_pull_request_projection(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<Option<LocalPullRequestProjectionRecord>> {
        local_pull_request_projection::get_local_pull_request_projection(
            self,
            &repository_identity,
            &id,
        )
    }

    pub async fn list_local_pull_request_projections(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<LocalPullRequestProjectionRecord>> {
        local_pull_request_projection::list_local_pull_request_projections(
            self,
            &repository_identity,
        )
    }

    pub async fn delete_local_pull_request_projection(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<bool> {
        local_pull_request_projection::delete_local_pull_request_projection(
            self,
            &repository_identity,
            &id,
        )
    }

    pub async fn delete_local_pull_request_projection_if_unchanged(
        &self,
        projection: LocalPullRequestProjectionRecord,
    ) -> Result<bool> {
        local_pull_request_projection::delete_local_pull_request_projection_if_unchanged(
            self,
            &projection,
        )
    }

    pub async fn snapshot_review_publication(
        &self,
        selector: ReviewPublicationSelector,
    ) -> Result<ReviewPublicationBaseline> {
        self.read_snapshot(move |snapshot| {
            review_analysis::snapshot_review_publication(snapshot, &selector)
        })
        .await
    }

    pub async fn publish_review_analysis(
        &self,
        baseline: ReviewPublicationBaseline,
        analysis: ReviewAnalysis,
        inventory: ReviewAnalysisInventory,
        capture: ReviewComparisonCapture,
        saved_at: i64,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&(&analysis, &inventory, &capture))?, move |durable| {
            review_analysis::publish_review_analysis(
                durable, &baseline, &analysis, &inventory, &capture, saved_at,
            )
        })
        .await
    }

    pub async fn begin_review_analysis_publication(
        &self,
        baseline: ReviewPublicationBaseline,
        analysis: ReviewAnalysis,
        inventory: ReviewAnalysisInventory,
        capture: ReviewComparisonCapture,
        saved_at: i64,
    ) -> Result<shared_types::ReviewAnalysisManifest> {
        self.write_durable(payload_bytes_of(&(&analysis, &inventory, &capture))?, move |durable| {
            review_analysis::begin_review_analysis_publication(
                durable, &baseline, &analysis, &inventory, &capture, saved_at,
            )
        })
        .await
    }

    pub async fn publish_review_analysis_stacks(
        &self,
        scope: ReviewAnalysisScope,
        pages: Vec<ReviewAnalysisPage>,
    ) -> Result<shared_types::ReviewAnalysisManifest> {
        self.write_durable(payload_bytes_of(&pages)?, move |durable| {
            review_analysis::publish_review_analysis_stacks(durable, &scope, &pages)
        })
        .await
    }

    pub async fn complete_review_analysis_publication(
        &self,
        scope: ReviewAnalysisScope,
        generation: String,
        capture: ReviewComparisonCapture,
        expected_link: Option<RepositoryProviderLinkRecord>,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&(&capture, &expected_link))?, move |durable| {
            review_analysis::complete_review_analysis_publication(
                durable,
                &scope,
                &generation,
                &capture,
                expected_link.as_ref(),
            )
        })
        .await
    }

    pub async fn get_review_analysis_manifest(
        &self,
        scope: ReviewAnalysisScope,
    ) -> Result<Option<shared_types::ReviewAnalysisManifest>> {
        self.read_snapshot(move |snapshot| {
            review_analysis::get_review_analysis_manifest(snapshot, &scope)
        })
        .await
    }

    pub async fn get_review_analysis_order_rule_digest(
        &self,
        scope: ReviewAnalysisScope,
    ) -> Result<Option<String>> {
        self.read_snapshot(move |snapshot| {
            review_analysis::get_review_analysis_order_rule_digest(snapshot, &scope)
        })
        .await
    }

    pub async fn get_review_analysis_page(
        &self,
        scope: ReviewAnalysisScope,
        ordinal: u32,
    ) -> Result<Option<shared_types::ReviewAnalysisPage>> {
        self.read_snapshot(move |snapshot| {
            review_analysis::get_review_analysis_page(snapshot, &scope, ordinal)
        })
        .await
    }

    pub async fn get_review_analysis_file(
        &self,
        scope: ReviewAnalysisScope,
        file_id: String,
    ) -> Result<Option<shared_types::ReviewFile>> {
        let cache = Arc::clone(&self.review_page_cache);
        self.read_snapshot(move |snapshot| {
            let mut cache = cache.lock().map_err(|_| {
                sql_failure(
                    REVIEW_ANALYSIS_DECODE_OPERATION,
                    STORE_SUBJECT,
                    "review analysis page cache lock is poisoned".to_owned(),
                )
            })?;
            review_analysis::get_review_analysis_file_cached(snapshot, &scope, &file_id, &mut cache)
        })
        .await
    }

    pub async fn has_review_analysis(&self, scope: ReviewAnalysisScope) -> Result<bool> {
        self.read_snapshot(move |snapshot| review_analysis::has_review_analysis(snapshot, &scope))
            .await
    }

    pub async fn current_review_analysis_scope(
        &self,
        selector: ReviewPublicationSelector,
    ) -> Result<Option<ReviewAnalysisScope>> {
        self.read_snapshot(move |snapshot| {
            review_analysis::current_review_analysis_scope(snapshot, &selector)
        })
        .await
    }

    pub async fn load_review_node_expansions(
        &self,
        scope: ReviewAnalysisScope,
        ordinal: u32,
    ) -> Result<Option<Vec<shared_types::ReviewNodeId>>> {
        self.read_snapshot(move |snapshot| {
            review_analysis::load_review_node_expansions(snapshot, &scope, ordinal)
        })
        .await
    }

    pub async fn set_review_density(&self, request: SetReviewDensityRequest) -> Result<()> {
        self.write_durable(payload_bytes_of(&request)?, move |durable| {
            review_analysis::set_review_density(durable, &request)
        })
        .await
    }

    pub async fn review_density(
        &self,
        provider_account_id: String,
    ) -> Result<Option<ReviewDensity>> {
        self.read_snapshot(move |snapshot| {
            review_analysis::review_density(snapshot, &provider_account_id)
        })
        .await
    }

    pub async fn replace_configured_review_teammates(
        &self,
        provider_account_id: String,
        logins: Vec<String>,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&logins)?, move |durable| {
            review_analysis::replace_configured_review_teammates(
                durable,
                &provider_account_id,
                &logins,
            )
        })
        .await
    }

    pub async fn list_configured_review_teammates(
        &self,
        provider_account_id: String,
    ) -> Result<Vec<String>> {
        self.read_snapshot(move |snapshot| {
            review_analysis::list_configured_review_teammates(snapshot, &provider_account_id)
        })
        .await
    }

    pub async fn set_review_node_expanded(
        &self,
        request: SetReviewNodeExpandedRequest,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&request)?, move |durable| {
            review_analysis::set_review_node_expanded(durable, &request)
        })
        .await
    }

    pub async fn set_review_nodes_expanded(
        &self,
        request: SetReviewNodesExpandedRequest,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&request)?, move |durable| {
            review_analysis::set_review_nodes_expanded(durable, &request)
        })
        .await
    }
}
