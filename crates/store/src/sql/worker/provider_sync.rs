use super::*;
use crate::durable::DURABLE_RECORD_BUDGET_BYTES;
use crate::repository_configuration::REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES;
use crate::sql::DURABLE_RECORD_LIST_LIMIT;

impl SqlStore {
    pub async fn seed_default_presets_once(
        &self,
        account: ProviderAccountRecord,
        seeded_at: i64,
    ) -> Result<PresetSeedOutcome> {
        self.commit_snapshot(payload_bytes_of(&account)?, move |snapshot, writes| {
            store::seed_default_presets_once(snapshot, writes, &account, seeded_at)
        })
        .await
    }

    pub async fn begin_pull_request_refresh(
        &self,
        scope: PullRequestSyncScope,
        started_at: i64,
    ) -> Result<PullRequestSyncState> {
        self.write_durable(payload_bytes_of(&(&scope, &started_at))?, move |durable| {
            store::begin_pull_request_refresh(durable, &scope, started_at)
        })
        .await
    }

    pub async fn begin_pull_request_full_refresh(
        &self,
        scope: PullRequestSyncScope,
        started_at: i64,
    ) -> Result<PullRequestSyncState> {
        self.write_durable(payload_bytes_of(&(&scope, &started_at))?, move |durable| {
            store::begin_pull_request_full_refresh(durable, &scope, started_at)
        })
        .await
    }

    pub async fn ingest_pull_request_page(
        &self,
        page: PullRequestPage,
    ) -> Result<PullRequestPageOutcome> {
        self.write_durable(payload_bytes_of(&page)?, move |durable| {
            store::ingest_pull_request_page(durable, &page)
        })
        .await
    }

    pub async fn fail_pull_request_refresh(
        &self,
        scope: PullRequestSyncScope,
        generation: i64,
        expected_revision: i64,
        failure: PullRequestSyncFailure,
        failed_at: i64,
    ) -> Result<PullRequestSyncState> {
        self.write_durable(payload_bytes_of(&failure)?, move |durable| {
            store::fail_pull_request_refresh(
                durable,
                &scope,
                generation,
                expected_revision,
                failure,
                failed_at,
            )
        })
        .await
    }

    pub async fn find_pull_request_sync_state(
        &self,
        scope: PullRequestSyncScope,
    ) -> Result<Option<PullRequestSyncState>> {
        self.read_snapshot(move |snapshot| store::find_pull_request_sync_state(snapshot, &scope))
            .await
    }

    pub async fn register_provider_account(
        &self,
        registration: ProviderAccountRegistration,
    ) -> Result<ProviderAccountRecord> {
        self.write_durable(payload_bytes_of(&registration)?, move |durable| {
            pull_request_cache::register_provider_account(durable, &registration)
        })
        .await
    }

    pub async fn adopt_credential_reference(
        &self,
        registration: ProviderAccountRegistration,
        former: CredentialReference,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&registration)?, move |durable| {
            pull_request_cache::adopt_credential_reference(durable, &registration, &former)
        })
        .await
    }

    pub async fn register_pull_request_cache(
        &self,
        registration: PullRequestCacheRegistration,
    ) -> Result<RegisteredPullRequestCache> {
        self.write_durable(payload_bytes_of(&registration)?, move |durable| {
            pull_request_cache::register_pull_request_cache(durable, &registration)
        })
        .await
    }

    pub async fn rebind_pull_request_cache_account(
        &self,
        expected: ProviderAccountRecord,
        replacement: CredentialReference,
    ) -> Result<ProviderAccountRecord> {
        self.write_durable(payload_bytes_of(&(&expected, &replacement))?, move |durable| {
            pull_request_cache::rebind_pull_request_cache_account(durable, &expected, &replacement)
        })
        .await
    }

    pub async fn read_pull_request_cache(
        &self,
        scope: PullRequestSyncScope,
        after: Option<PullRequestCacheCursor>,
    ) -> Result<PullRequestCacheSnapshot> {
        self.read_snapshot(move |snapshot| {
            pull_request_cache::read_pull_request_cache(snapshot, &scope, after.as_ref())
        })
        .await
    }

    pub async fn read_pull_request_cache_filtered(
        &self,
        scope: PullRequestSyncScope,
        state: Option<PullRequestState>,
        after: Option<PullRequestCacheCursor>,
    ) -> Result<PullRequestCacheSnapshot> {
        self.read_snapshot(move |snapshot| {
            pull_request_cache::read_pull_request_cache_filtered(
                snapshot,
                &scope,
                state,
                after.as_ref(),
            )
        })
        .await
    }

    pub async fn list_pull_request_cache_targets(
        &self,
        after: Option<PullRequestCacheTargetCursor>,
    ) -> Result<PullRequestCacheTargets> {
        self.read_snapshot(move |snapshot| {
            pull_request_cache::list_pull_request_cache_targets(snapshot, after.as_ref())
        })
        .await
    }

    pub async fn next_conflict_retry_after(
        &self,
        provider_account_id: RecordId,
    ) -> Result<Option<pull_request_cache::ConflictRetrySchedule>> {
        self.read_snapshot(move |snapshot| {
            pull_request_cache::next_conflict_retry_after(snapshot, &provider_account_id)
        })
        .await
    }

    pub async fn list_repository_configurations(
        &self,
        repository_identity: &str,
    ) -> Result<Vec<RepositoryConfiguration>> {
        let identity = repository_identity.to_owned();
        self.read_snapshot(move |snapshot| {
            durable_blob::list(
                snapshot,
                &REPOSITORY_CONFIGURATION,
                &RecordKey::new().text(&identity),
                DURABLE_RECORD_LIST_LIMIT,
                DURABLE_RECORD_BUDGET_BYTES,
                REPOSITORY_CONFIGURATION_RECORD_BUDGET_BYTES,
            )?
            .into_iter()
            .map(|row| crate::repository_configuration::decode(&identity, &row.key, &row.payload))
            .collect()
        })
        .await
    }

    pub async fn close(&self) -> Result<()> {
        if let Some(watcher) = &self.recovery_watcher {
            watcher.stop();
        }
        let stopped = self.profile_changes.stop();
        let engine_closed = self.durable.close();
        self.with_writer_state(WorkerState::close).await.and(stopped).and(engine_closed)
    }

    pub async fn claim_pull_request_inbox_poll(
        &self,
        account: RecordId,
        now: i64,
        minimum_delay_seconds: u32,
    ) -> Result<PullRequestInboxPollClaim> {
        let durable = self.durable_handle();
        let peek_durable = durable.clone();
        let peek_account = account.clone();
        let refused = self
            .read(move || {
                pull_request_inbox_poll::unclaimable_pull_request_inbox_poll(
                    &peek_durable.snapshot()?,
                    &peek_account,
                    now,
                )
            })
            .await?;
        if let Some(claim) = refused {
            return Ok(claim);
        }
        self.write(payload_bytes_of(&(&account, &minimum_delay_seconds, &now))?, move || {
            pull_request_inbox_poll::claim_pull_request_inbox_poll(
                &durable,
                &account,
                now,
                minimum_delay_seconds,
            )
        })
        .await
    }

    pub async fn extend_pull_request_inbox_poll(
        &self,
        account: RecordId,
        next_poll_at: i64,
    ) -> Result<i64> {
        self.write_durable(payload_bytes_of(&(&account, &next_poll_at))?, move |durable| {
            pull_request_inbox_poll::extend_pull_request_inbox_poll(durable, &account, next_poll_at)
        })
        .await
    }

    pub async fn begin_pull_request_inbox_sweep(
        &self,
        provider_account_id: RecordId,
        bucket: PullRequestInboxBucket,
        scope: PrInboxStateScope,
        started_at: i64,
    ) -> Result<PullRequestInboxSweep> {
        self.maintenance_durable(
            payload_bytes_of(&(&bucket, &scope, &provider_account_id, &started_at))?,
            move |durable| {
                pull_request_inbox::begin_pull_request_inbox_sweep(
                    durable,
                    &provider_account_id,
                    bucket,
                    scope,
                    started_at,
                )
            },
        )
        .await
    }

    pub async fn pull_request_inbox_scope_states(
        &self,
        provider_account_ids: Vec<RecordId>,
        scope: PrInboxStateScope,
    ) -> Result<Vec<PullRequestInboxState>> {
        self.read_snapshot(move |snapshot| {
            pull_request_inbox::scope_states(snapshot, &provider_account_ids, scope)
        })
        .await
    }

    pub async fn apply_pull_request_inbox_page(
        &self,
        sweep: PullRequestInboxSweep,
        items: Vec<PullRequestInboxObservation>,
        observed_at: i64,
    ) -> Result<PullRequestInboxPageOutcome> {
        self.write_durable(payload_bytes_of(&(&sweep, &items))?, move |durable| {
            store::apply_pull_request_inbox_page(durable, &sweep, &items, observed_at)
        })
        .await
    }

    pub async fn finish_pull_request_inbox_sweep(
        &self,
        sweep: PullRequestInboxSweep,
        outcome: PullRequestInboxSweepOutcome,
        finished_at: i64,
    ) -> Result<PullRequestInboxSweepFinish> {
        self.maintenance_durable(payload_bytes_of(&(&sweep, &outcome))?, move |durable| {
            pull_request_inbox::finish_pull_request_inbox_sweep(
                durable,
                &sweep,
                outcome,
                finished_at,
            )
        })
        .await
    }

    pub async fn list_pull_request_inbox(
        &self,
        provider_account_ids: Vec<RecordId>,
        bucket: PullRequestInboxBucket,
        state: PrQueryState,
        filter: PrInboxFilter,
        limit: u32,
    ) -> Result<PullRequestInboxListing> {
        self.list_pull_request_inbox_page(provider_account_ids, bucket, state, filter, limit, 0)
            .await
    }

    pub async fn list_pull_request_inbox_page(
        &self,
        provider_account_ids: Vec<RecordId>,
        bucket: PullRequestInboxBucket,
        state: PrQueryState,
        filter: PrInboxFilter,
        limit: u32,
        offset: usize,
    ) -> Result<PullRequestInboxListing> {
        self.read_snapshot(move |snapshot| {
            pull_request_inbox::list_pull_request_inbox(
                snapshot,
                &provider_account_ids,
                bucket,
                &state,
                &filter,
                limit,
                offset,
            )
        })
        .await
    }

    pub async fn upsert_saved_pr_inbox_filter(
        &self,
        record: SavedPrInboxFilterRecord,
    ) -> Result<()> {
        pr_inbox_filters::upsert_saved_pr_inbox_filter(self, &record)
    }

    pub async fn defer_pull_request(
        &self,
        deferral: crate::StoredPullRequestDeferral,
        minutes: u64,
    ) -> Result<()> {
        crate::pull_request_deferrals::defer_pull_request(self, &deferral, minutes)
    }

    pub async fn undefer_pull_request(&self, pull_request_key: String) -> Result<()> {
        crate::pull_request_deferrals::undefer_pull_request(self, &pull_request_key)
    }

    pub async fn list_pull_request_deferrals(
        &self,
    ) -> Result<Vec<crate::StoredPullRequestDeferral>> {
        crate::pull_request_deferrals::list_pull_request_deferrals(self)
    }

    pub async fn last_pull_request_defer_minutes(&self) -> Result<Option<u64>> {
        crate::pull_request_deferrals::last_pull_request_defer_minutes(self)
    }

    pub async fn load_saved_pr_inbox_filters(&self) -> Result<SavedPrInboxFilterLoad> {
        pr_inbox_filters::load_saved_pr_inbox_filters(self)
    }

    pub async fn delete_saved_pr_inbox_filter(&self, id: RecordId) -> Result<()> {
        pr_inbox_filters::delete_saved_pr_inbox_filter(self, &id)
    }

    pub async fn replace_provider_account_teams(
        &self,
        provider_account_id: RecordId,
        teams: ViewerTeams,
        refreshed_at: i64,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&teams)?, move |durable| {
            provider_account_teams::replace_provider_account_teams(
                durable,
                &provider_account_id,
                &teams,
                refreshed_at,
            )
        })
        .await
    }

    pub async fn replace_provider_account_teams_if_newer(
        &self,
        provider_account_id: RecordId,
        teams: ViewerTeams,
        refreshed_at: i64,
    ) -> Result<bool> {
        self.write_durable(payload_bytes_of(&teams)?, move |durable| {
            provider_account_teams::replace_provider_account_teams_if_newer(
                durable,
                &provider_account_id,
                &teams,
                refreshed_at,
            )
        })
        .await
    }

    pub async fn clear_provider_account_teams_if_refresh_matches(
        &self,
        provider_account_id: RecordId,
        refreshed_at: i64,
    ) -> Result<()> {
        self.write_durable(
            payload_bytes_of(&(&provider_account_id, &refreshed_at))?,
            move |durable| {
                provider_account_teams::clear_provider_account_teams_if_refresh_matches(
                    durable,
                    &provider_account_id,
                    refreshed_at,
                )
            },
        )
        .await
    }

    pub async fn find_provider_account_team_refresh(
        &self,
        provider_account_id: RecordId,
    ) -> Result<Option<ProviderAccountTeamRefresh>> {
        self.read_snapshot(move |snapshot| {
            provider_account_teams::find_provider_account_team_refresh(
                snapshot,
                &provider_account_id,
            )
        })
        .await
    }

    pub async fn find_provider_accounts_teams(
        &self,
        provider_account_ids: Vec<RecordId>,
    ) -> Result<Vec<Option<ViewerTeams>>> {
        self.read_snapshot(move |snapshot| {
            provider_account_teams::find_provider_accounts_teams(snapshot, &provider_account_ids)
        })
        .await
    }

    pub async fn upsert_conditional_validator(
        &self,
        record: ConditionalValidatorRecord,
    ) -> Result<usize> {
        self.write_engine(payload_bytes_of(&record)?, move |engine| {
            conditional_validators::upsert_conditional_validator(engine, &record)
        })
        .await
    }

    pub async fn load_conditional_validators(
        &self,
        account_scope: String,
    ) -> Result<Vec<ConditionalValidatorRecord>> {
        self.read_engine(move |engine| {
            conditional_validators::load_conditional_validators(engine, &account_scope)
        })
        .await
    }

    pub async fn delete_conditional_validator(
        &self,
        account_scope: String,
        request_key: String,
    ) -> Result<usize> {
        self.write_engine(payload_bytes_of(&(&account_scope, &request_key))?, move |engine| {
            conditional_validators::delete_conditional_validator(
                engine,
                &account_scope,
                &request_key,
            )
        })
        .await
    }

    pub async fn delete_conditional_validators_for_scope(
        &self,
        account_scope: String,
    ) -> Result<usize> {
        self.write_engine(payload_bytes_of(&account_scope)?, move |engine| {
            conditional_validators::delete_conditional_validators_for_scope(engine, &account_scope)
        })
        .await
    }
}
