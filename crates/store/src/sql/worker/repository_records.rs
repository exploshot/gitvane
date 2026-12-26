use super::*;

impl SqlStore {
    pub async fn list_repositories(&self) -> Result<Vec<RepositoryRecord>> {
        self.read_snapshot(store::list_repositories).await
    }

    pub async fn find_repository(&self, id: RecordId) -> Result<Option<RepositoryRecord>> {
        self.read_snapshot(move |snapshot| store::find_repository(snapshot, &id)).await
    }

    pub async fn find_repository_by_canonical_git_dir(
        &self,
        canonical_git_dir: LocalDirectoryPath,
    ) -> Result<Option<RepositoryRecord>> {
        self.read_snapshot(move |snapshot| {
            store::find_repository_by_canonical_git_dir(snapshot, &canonical_git_dir)
        })
        .await
    }

    pub async fn upsert_worktree(&self, record: WorktreeRecord) -> Result<()> {
        self.commit_snapshot(payload_bytes_of(&record)?, move |snapshot, writes| {
            store::upsert_worktree(snapshot, writes, &record)
        })
        .await
    }

    pub async fn list_worktrees(&self, repository_id: RecordId) -> Result<Vec<WorktreeRecord>> {
        self.read_snapshot(move |snapshot| store::list_worktrees(snapshot, &repository_id)).await
    }

    pub async fn find_worktree(&self, id: RecordId) -> Result<Option<WorktreeRecord>> {
        self.read_snapshot(move |snapshot| store::find_worktree(snapshot, &id)).await
    }

    pub async fn upsert_provider_account(&self, record: ProviderAccountRecord) -> Result<()> {
        self.commit_snapshot(payload_bytes_of(&record)?, move |snapshot, writes| {
            store::upsert_provider_account(snapshot, writes, &record)
        })
        .await
    }

    pub async fn list_provider_accounts(&self) -> Result<Vec<ProviderAccountRecord>> {
        self.read_snapshot(store::list_provider_accounts).await
    }

    pub async fn find_provider_account(
        &self,
        id: RecordId,
    ) -> Result<Option<ProviderAccountRecord>> {
        self.read_snapshot(move |snapshot| store::find_provider_account(snapshot, &id)).await
    }

    pub async fn find_provider_account_by_natural_key(
        &self,
        provider_kind: StoredProviderKind,
        host: ProviderHost,
        origin: String,
        remote_account_id: String,
    ) -> Result<Option<ProviderAccountRecord>> {
        self.read_snapshot(move |snapshot| {
            store::find_provider_account_by_natural_key(
                snapshot,
                provider_kind,
                &host,
                &origin,
                &remote_account_id,
            )
        })
        .await
    }

    pub async fn list_provider_repositories(
        &self,
        provider_account_id: RecordId,
    ) -> Result<ProviderRepositoryListing> {
        self.read_snapshot(move |snapshot| {
            store::list_provider_repositories(snapshot, &provider_account_id)
        })
        .await
    }

    pub async fn find_provider_repository_by_full_path(
        &self,
        provider_account_id: RecordId,
        full_path: String,
    ) -> Result<Option<ProviderRepositoryRecord>> {
        self.read_snapshot(move |snapshot| {
            store::find_provider_repository_by_full_path(snapshot, &provider_account_id, &full_path)
        })
        .await
    }

    pub async fn find_provider_repositories_by_accounts_and_full_path(
        &self,
        provider_account_ids: Vec<RecordId>,
        full_path: String,
    ) -> Result<Vec<ProviderRepositoryRecord>> {
        self.read_snapshot(move |snapshot| {
            store::find_provider_repositories_by_accounts_and_full_path(
                snapshot,
                &provider_account_ids,
                &full_path,
            )
        })
        .await
    }

    pub async fn find_linked_repositories_by_accounts_and_full_path(
        &self,
        provider_account_ids: Vec<RecordId>,
        full_path: String,
    ) -> Result<
        Vec<(ProviderRepositoryRecord, RepositoryProviderLinkRecord, Option<RepositoryRecord>)>,
    > {
        self.read_snapshot(move |snapshot| {
            store::find_linked_repositories_by_accounts_and_full_path(
                snapshot,
                &provider_account_ids,
                &full_path,
            )
        })
        .await
    }

    pub async fn find_provider_repository_by_remote_id(
        &self,
        provider_account_id: RecordId,
        remote_repository_id: String,
    ) -> Result<Option<ProviderRepositoryRecord>> {
        self.read_snapshot(move |snapshot| {
            store::find_provider_repository_by_remote_id(
                snapshot,
                &provider_account_id,
                &remote_repository_id,
            )
        })
        .await
    }

    pub async fn cache_provider_repository(
        &self,
        provider_account_id: RecordId,
        remote_repository_id: String,
        full_path: String,
    ) -> Result<ProviderRepositoryRecord> {
        self.write_durable(
            payload_bytes_of(&(&remote_repository_id, &full_path))?,
            move |durable| {
                store::cache_provider_repository(
                    durable,
                    &provider_account_id,
                    &remote_repository_id,
                    &full_path,
                )
            },
        )
        .await
    }

    pub async fn rename_provider_repository(
        &self,
        provider_account_id: RecordId,
        remote_repository_id: String,
        full_path: String,
    ) -> Result<ProviderRepositoryRecord> {
        self.commit_snapshot(
            payload_bytes_of(&(&remote_repository_id, &full_path))?,
            move |snapshot, writes| {
                store::rename_provider_repository(
                    snapshot,
                    writes,
                    &provider_account_id,
                    &remote_repository_id,
                    &full_path,
                )
            },
        )
        .await
    }

    pub async fn supersede_provider_repository_path(
        &self,
        cached: ProviderRepositoryRecord,
        remote_repository_id: String,
        full_path: String,
    ) -> Result<ProviderRepositoryRecord> {
        self.write_durable(
            payload_bytes_of(&(&cached, &remote_repository_id, &full_path))?,
            move |durable| {
                store::supersede_provider_repository_path(
                    durable,
                    &cached,
                    &remote_repository_id,
                    &full_path,
                )
            },
        )
        .await
    }

    pub async fn find_provider_repository(
        &self,
        id: RecordId,
    ) -> Result<Option<ProviderRepositoryRecord>> {
        self.read_snapshot(move |snapshot| store::find_provider_repository(snapshot, &id)).await
    }

    pub async fn find_provider_repository_history(
        &self,
        id: RecordId,
    ) -> Result<Option<crate::sql::records::ProviderRepositoryHistoryRecord>> {
        self.read_snapshot(move |snapshot| store::find_provider_repository_history(snapshot, &id))
            .await
    }

    pub async fn find_provider_accounts_by_host(
        &self,
        host: ProviderHost,
    ) -> Result<Vec<ProviderAccountRecord>> {
        self.read_snapshot(move |snapshot| store::find_provider_accounts_by_host(snapshot, &host))
            .await
    }

    pub async fn find_repository_provider_link_by_provider_repository(
        &self,
        provider_repository_id: RecordId,
    ) -> Result<Option<RepositoryProviderLinkRecord>> {
        self.read_snapshot(move |snapshot| {
            store::find_repository_provider_link_by_provider_repository(
                snapshot,
                &provider_repository_id,
            )
        })
        .await
    }

    pub async fn find_repository_provider_link_by_local_repository(
        &self,
        local_repository_id: RecordId,
    ) -> Result<Option<RepositoryProviderLinkRecord>> {
        self.read_snapshot(move |snapshot| {
            store::find_repository_provider_link_by_local_repository(snapshot, &local_repository_id)
        })
        .await
    }

    pub async fn persist_repository_provider_link(
        &self,
        repository: RepositoryRecord,
        provider_repository: ProviderRepositoryRecord,
        updated_at: i64,
    ) -> Result<RepositoryProviderLinkOutcome> {
        self.write_durable(
            payload_bytes_of(&(&repository, &provider_repository))?,
            move |durable| {
                store::persist_repository_provider_link(
                    durable,
                    &repository,
                    &provider_repository,
                    updated_at,
                )
            },
        )
        .await
    }

    pub async fn relink_repository_provider_link(
        &self,
        repository: RepositoryRecord,
        provider_repository: ProviderRepositoryRecord,
        updated_at: i64,
    ) -> Result<RepositoryProviderLinkOutcome> {
        self.write_durable(
            payload_bytes_of(&(&repository, &provider_repository))?,
            move |durable| {
                store::relink_repository_provider_link(
                    durable,
                    &repository,
                    &provider_repository,
                    updated_at,
                )
            },
        )
        .await
    }

    pub async fn relink_repository_provider_link_if_current(
        &self,
        repository: RepositoryRecord,
        provider_repository: ProviderRepositoryRecord,
        updated_at: i64,
        expected_link: RepositoryProviderLinkRecord,
    ) -> Result<RepositoryProviderLinkOutcome> {
        self.write_durable(
            payload_bytes_of(&(&repository, &provider_repository, &expected_link))?,
            move |durable| {
                store::relink_repository_provider_link_if_current(
                    durable,
                    &repository,
                    &provider_repository,
                    updated_at,
                    &expected_link,
                )
            },
        )
        .await
    }

    pub async fn remove_repository_provider_link(
        &self,
        provider_repository_id: RecordId,
        link_id: RecordId,
        local_repository_id: RecordId,
    ) -> Result<usize> {
        self.commit_snapshot(
            payload_bytes_of(&(&link_id, &local_repository_id, &provider_repository_id))?,
            move |snapshot, writes| {
                store::remove_repository_provider_link(
                    snapshot,
                    writes,
                    &provider_repository_id,
                    &link_id,
                    &local_repository_id,
                )
            },
        )
        .await
    }

    pub async fn upsert_pull_request(
        &self,
        record: PullRequestRecord,
    ) -> Result<HeadReconciliation> {
        self.write_durable(payload_bytes_of(&record)?, move |durable| {
            store::upsert_pull_request(durable, &record)
        })
        .await
    }

    pub async fn align_pull_request_observation(
        &self,
        provider_repository_id: RecordId,
        number: i32,
        head_oid: CommitOid,
        base_oid: Option<CommitOid>,
        observed_at: i64,
    ) -> Result<HeadReconciliation> {
        self.write_durable(
            payload_bytes_of(&(
                &provider_repository_id,
                &number,
                &head_oid,
                &base_oid,
                &observed_at,
            ))?,
            move |durable| {
                store::align_pull_request_observation(
                    durable,
                    &provider_repository_id,
                    number,
                    &head_oid,
                    base_oid.as_ref(),
                    observed_at,
                )
            },
        )
        .await
    }

    pub async fn insert_review_pull_request_if_missing(
        &self,
        record: PullRequestRecord,
    ) -> Result<RecordId> {
        self.write_durable(payload_bytes_of(&record)?, move |durable| {
            store::insert_review_pull_request_if_missing(durable, &record)
        })
        .await
    }

    pub async fn advance_pull_request_head(
        &self,
        pull_request_id: RecordId,
        head_oid: CommitOid,
        observed_at: i64,
    ) -> Result<HeadReconciliation> {
        self.write_durable(
            payload_bytes_of(&(&head_oid, &observed_at, &pull_request_id))?,
            move |durable| {
                store::advance_pull_request_head(durable, &pull_request_id, &head_oid, observed_at)
            },
        )
        .await
    }

    pub async fn list_pull_requests(
        &self,
        provider_repository_id: RecordId,
    ) -> Result<Vec<PullRequestRecord>> {
        self.read_snapshot(move |snapshot| {
            store::list_pull_requests(snapshot, &provider_repository_id)
        })
        .await
    }

    pub async fn list_pull_requests_updated_since(
        &self,
        provider_repository_id: RecordId,
        since: i64,
    ) -> Result<Vec<PullRequestRecord>> {
        self.read_snapshot(move |snapshot| {
            store::list_pull_requests_updated_since(snapshot, &provider_repository_id, since)
        })
        .await
    }

    pub async fn list_pull_request_identities(
        &self,
        provider_repository_id: RecordId,
    ) -> Result<Vec<(RecordId, i32)>> {
        self.read_snapshot(move |snapshot| {
            store::list_pull_request_identities(snapshot, &provider_repository_id)
        })
        .await
    }

    pub async fn list_open_pull_request_numbers(
        &self,
        provider_repository_id: RecordId,
    ) -> Result<Vec<i32>> {
        self.read_snapshot(move |snapshot| {
            store::list_open_pull_request_numbers(snapshot, &provider_repository_id)
        })
        .await
    }

    pub async fn list_pull_requests_matching_filter(
        &self,
        filter: PrQuery,
    ) -> Result<SavedPrViewMatches> {
        self.read_snapshot(move |snapshot| {
            store::list_pull_requests_matching_filter(snapshot, &filter)
        })
        .await
    }

    pub async fn list_pull_requests_matching_filter_for_accounts(
        &self,
        account_ids: Vec<RecordId>,
        filter: PrQuery,
    ) -> Result<SavedPrViewMatches> {
        self.read_snapshot(move |snapshot| {
            store::list_pull_requests_matching_filter_for_accounts(snapshot, &account_ids, &filter)
        })
        .await
    }

    pub async fn find_pull_request(&self, id: RecordId) -> Result<Option<PullRequestRecord>> {
        self.read_snapshot(move |snapshot| store::find_pull_request(snapshot, &id)).await
    }

    pub async fn find_pull_request_by_provider_repository_and_remote_id(
        &self,
        provider_repository_id: RecordId,
        remote_pull_request_id: String,
    ) -> Result<Option<PullRequestRecord>> {
        self.read_snapshot(move |snapshot| {
            store::find_pull_request_by_provider_repository_and_remote_id(
                snapshot,
                &provider_repository_id,
                &remote_pull_request_id,
            )
        })
        .await
    }

    pub async fn find_pull_request_by_provider_repository_and_number(
        &self,
        provider_repository_id: RecordId,
        number: i32,
    ) -> Result<Option<PullRequestRecord>> {
        self.read_snapshot(move |snapshot| {
            store::find_pull_request_by_provider_repository_and_number(
                snapshot,
                &provider_repository_id,
                number,
            )
        })
        .await
    }

    pub async fn save_review_draft(
        &self,
        draft: ReviewDraftRecord,
        comments: Vec<DraftCommentRecord>,
        expected_revision: Option<String>,
    ) -> Result<usize> {
        self.write_durable(payload_bytes_of(&(&draft, &comments))?, move |durable| {
            store::save_review_draft(durable, &draft, &comments, expected_revision.as_deref())
                .map(|(count, _)| count)
        })
        .await
    }

    pub async fn save_review_draft_for_revision(
        &self,
        draft: ReviewDraftRecord,
        comments: Vec<DraftCommentRecord>,
        expected_revision: Option<String>,
    ) -> Result<String> {
        self.write_durable(payload_bytes_of(&(&draft, &comments))?, move |durable| {
            store::save_review_draft(durable, &draft, &comments, expected_revision.as_deref())
                .map(|(_, revision)| revision)
        })
        .await
    }

    pub async fn find_review_draft(&self, id: RecordId) -> Result<Option<ReviewDraftRecord>> {
        self.read_snapshot(move |snapshot| store::find_review_draft(snapshot, &id)).await
    }

    pub async fn find_review_draft_submission_started_at(
        &self,
        id: RecordId,
    ) -> Result<Option<i64>> {
        self.read_snapshot(move |snapshot| {
            store::find_review_draft_submission_started_at(snapshot, &id)
        })
        .await
    }

    pub async fn list_review_drafts_for_pull_request(
        &self,
        pull_request_id: RecordId,
    ) -> Result<Vec<ReviewDraftRecord>> {
        self.read_snapshot(move |snapshot| {
            store::list_review_drafts_for_pull_request(snapshot, &pull_request_id)
        })
        .await
    }

    pub async fn list_review_drafts_by_state(
        &self,
        state: OutboxState,
    ) -> Result<Vec<ReviewDraftRecord>> {
        self.read_snapshot(move |snapshot| store::list_review_drafts_by_state(snapshot, state))
            .await
    }

    pub async fn append_draft_comment(&self, comment: DraftCommentRecord) -> Result<AnchorState> {
        self.commit_snapshot(payload_bytes_of(&comment)?, move |snapshot, writes| {
            store::append_draft_comment(snapshot, writes, &comment)
        })
        .await
    }

    pub async fn list_draft_comments(
        &self,
        review_draft_id: RecordId,
    ) -> Result<Vec<StoredDraftComment>> {
        self.read_snapshot(move |snapshot| store::list_draft_comments(snapshot, &review_draft_id))
            .await
    }

    pub async fn count_draft_comments(&self, review_draft_id: RecordId) -> Result<i64> {
        self.read_snapshot(move |snapshot| store::count_draft_comments(snapshot, &review_draft_id))
            .await
    }

    pub async fn transition_review_draft_state(
        &self,
        id: RecordId,
        expected: OutboxState,
        next: OutboxState,
        updated_at: i64,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&(&id, &updated_at))?, move |durable| {
            store::transition_review_draft_state(durable, &id, expected, next, updated_at)
        })
        .await
    }

    pub async fn recover_interrupted_review_draft_submission(
        &self,
        id: RecordId,
        recovered_at: i64,
    ) -> Result<()> {
        let durable = self.durable_handle();
        self.with_writer_state(move |state| {
            let _owner = if state.gui_owner_lock.is_some() {
                None
            } else {
                Some(acquire_gui_owner_lock(&state.path)?)
            };
            let _submission = acquire_review_submission_lock(&state.path, true)?;
            store::transition_review_draft_state(
                &durable,
                &id,
                OutboxState::Sending,
                OutboxState::Uncertain,
                recovered_at,
            )
        })
        .await
    }

    pub async fn begin_review_draft_submission(
        &self,
        id: RecordId,
        expected_pull_request_id: RecordId,
        updated_at: i64,
        server_started_at: Option<i64>,
        expected_revision: Option<String>,
    ) -> Result<(ReviewDraftRecord, Vec<StoredDraftComment>, ReviewSubmissionGuard)> {
        let durable = self.durable_handle();
        self.with_writer_state(move |state| {
            let lock = acquire_review_submission_lock(&state.path, false)?;
            let result = store::begin_review_draft_submission(
                &durable,
                &id,
                &expected_pull_request_id,
                updated_at,
                server_started_at,
                expected_revision.as_deref(),
            )?;
            Ok((result.0, result.1, ReviewSubmissionGuard { _lock: lock }))
        })
        .await
    }

    pub async fn discard_review_draft(&self, id: RecordId, discarded_at: i64) -> Result<()> {
        self.write_durable(payload_bytes_of(&(&discarded_at, &id))?, move |durable| {
            store::discard_review_draft(durable, &id, discarded_at)
        })
        .await
    }

    pub async fn confirm_review_draft_submission(
        &self,
        id: RecordId,
        confirmed_at: i64,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&(&id, &confirmed_at))?, move |durable| {
            store::confirm_review_draft_submission(durable, &id, confirmed_at)
        })
        .await
    }

    pub async fn reopen_unconfirmed_review_draft(
        &self,
        id: RecordId,
        reopened_at: i64,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&(&id, &reopened_at))?, move |durable| {
            store::reopen_unconfirmed_review_draft(durable, &id, reopened_at)
        })
        .await
    }

    pub async fn delete_draft_comment(&self, comment_id: RecordId) -> Result<bool> {
        self.commit_snapshot(payload_bytes_of(&comment_id)?, move |snapshot, writes| {
            store::delete_draft_comment(snapshot, writes, &comment_id)
        })
        .await
    }

    pub async fn follow_review_draft_base(
        &self,
        id: RecordId,
        base_oid: CommitOid,
        updated_at: i64,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&(&id, &base_oid))?, move |durable| {
            store::follow_review_draft_base(durable, &id, &base_oid, updated_at)
        })
        .await
    }

    pub async fn relocate_draft_comment_if_current(
        &self,
        expected_draft: ReviewDraftRecord,
        expected_comment: StoredDraftComment,
        line_start: i32,
        line_end: i32,
        anchor_head_oid: CommitOid,
        context_hash: String,
        relocated_at: i64,
    ) -> Result<bool> {
        self.write_durable(
            payload_bytes_of(&(&expected_draft, &expected_comment))?,
            move |durable| {
                store::relocate_draft_comment_if_current(
                    durable,
                    &expected_draft,
                    &expected_comment,
                    line_start,
                    line_end,
                    &anchor_head_oid,
                    &context_hash,
                    relocated_at,
                )
            },
        )
        .await
    }

    pub async fn upsert_saved_pr_view(&self, record: SavedPrViewRecord) -> Result<()> {
        self.commit_snapshot(payload_bytes_of(&record)?, move |snapshot, writes| {
            store::upsert_saved_pr_view(snapshot, writes, &record)
        })
        .await
    }

    pub async fn upsert_saved_pr_view_for_account(
        &self,
        account_id: RecordId,
        record: SavedPrViewRecord,
    ) -> Result<()> {
        self.write_durable(payload_bytes_of(&record)?, move |durable| {
            store::upsert_saved_pr_view_for_account(durable, &account_id, &record)
        })
        .await
    }

    pub async fn delete_saved_pr_view(&self, account_id: RecordId, id: RecordId) -> Result<()> {
        self.commit_snapshot(payload_bytes_of(&(&account_id, &id))?, move |snapshot, writes| {
            store::delete_saved_pr_view(snapshot, writes, &account_id, &id)
        })
        .await
    }

    pub async fn reorder_saved_pr_views(
        &self,
        account_id: RecordId,
        ordered_ids: Vec<RecordId>,
        updated_at: i64,
    ) -> Result<()> {
        self.commit_snapshot(payload_bytes_of(&ordered_ids)?, move |snapshot, writes| {
            store::reorder_saved_pr_views(snapshot, writes, &account_id, &ordered_ids, updated_at)
        })
        .await
    }

    pub async fn load_saved_pr_views_owned_by_account(
        &self,
        account_id: RecordId,
    ) -> Result<SavedPrViewLoad> {
        self.read_snapshot(move |snapshot| {
            store::load_saved_pr_views_owned_by_account(snapshot, &account_id)
        })
        .await
    }

    pub async fn count_pull_requests_matching_filter_for_accounts(
        &self,
        account_ids: Vec<RecordId>,
        filter: PrQuery,
    ) -> Result<SavedPrViewMatchCount> {
        self.read_snapshot(move |snapshot| {
            store::count_pull_requests_matching_filter_for_accounts(snapshot, &account_ids, &filter)
        })
        .await
    }

    pub async fn load_saved_pr_views(&self) -> Result<SavedPrViewLoad> {
        self.read_snapshot(store::load_saved_pr_views).await
    }

    pub async fn load_saved_pr_views_for_account(
        &self,
        account_id: RecordId,
    ) -> Result<SavedPrViewLoad> {
        self.read_snapshot(move |snapshot| {
            store::load_saved_pr_views_for_account(snapshot, &account_id)
        })
        .await
    }

    pub async fn find_saved_pr_view(&self, id: RecordId) -> Result<Option<SavedPrViewRecord>> {
        self.read_snapshot(move |snapshot| store::find_saved_pr_view(snapshot, &id)).await
    }

    pub async fn find_saved_pr_view_for_account(
        &self,
        account_id: RecordId,
        id: RecordId,
    ) -> Result<Option<SavedPrViewRecord>> {
        self.read_snapshot(move |snapshot| {
            store::find_saved_pr_view_for_account(snapshot, &account_id, &id)
        })
        .await
    }

    pub async fn list_pull_requests_matching_saved_view(
        &self,
        scope: RecordId,
        saved_view_id: RecordId,
    ) -> Result<SavedPrViewMatches> {
        self.read_snapshot(move |snapshot| {
            store::list_pull_requests_matching_saved_view(snapshot, &scope, &saved_view_id)
        })
        .await
    }
}
