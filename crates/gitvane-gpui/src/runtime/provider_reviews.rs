use super::*;
use crate::copy;

type AgedIssuePage = (ProviderRepository, ProviderIssuePage, ProviderKind, Option<i64>);

impl RepositoryRuntime {
    pub fn forget_removed_copies(&self) -> RuntimeFuture<()> {
        self.on_provider(|provider| async move { provider.forget_removed_copies().await })
    }

    pub fn reread_provider_accounts(&self) -> RuntimeFuture<ProviderAccountListing> {
        self.on_providers(
            |providers| async move { providers?.environment.provider().restore().await },
        )
    }

    pub fn ask_keychain_again(&self) -> RuntimeFuture<()> {
        self.on_providers(|providers| async move {
            ask_keychain_again()?;
            providers?.environment.provider().restore().await?;
            announce_keychain_answer();
            Ok(())
        })
    }

    pub fn set_sign_ins_aside(&self) -> RuntimeFuture<()> {
        self.on_providers(|providers| async move {
            set_unopened_sign_ins_aside().await?;
            providers?.environment.provider().restore().await?;
            announce_keychain_answer();
            Ok(())
        })
    }

    pub fn forge_repositories(
        &self,
        connection_id: String,
        query: ForgeRepositoryQuery,
    ) -> RuntimeFuture<ForgeRepositoryPage> {
        let local_repositories = self.recent_local_paths();
        self.on_provider(move |provider| async move {
            list_forge_repositories(provider.as_ref(), &connection_id, query, local_repositories)
                .await
        })
    }

    pub fn repository_pull_requests(
        &self,
        path: PathBuf,
        state: Option<PrQueryState>,
    ) -> RuntimeFuture<RepositoryPullRequests> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let providers = providers?;
            let source = repository_source(&session, path).await?;
            let environment = &providers.environment;
            let mut loaded =
                load_repository_pull_requests(environment, source.clone(), state.clone()).await?;
            if let RepositoryPullRequests::NotLinked(NotLinkedReason::CredentialStoreUnavailable) =
                loaded
                && let Some(RepositoryPullRequests::Linked(stored)) =
                    stored_repository_pull_requests(environment, source.clone(), state.clone())
                        .await?
            {
                let connection_id = &stored.repository.connection_id;
                environment.provider().restored_connection(connection_id).await?;
                loaded = load_repository_pull_requests(environment, source, state).await?;
            }
            if let RepositoryPullRequests::Linked(linked) = &mut loaded {
                use shared_types::pull_request_ipc::{PrCacheFreshness, PrStaleReason};
                if let PrCacheFreshness::Fresh { fetched_at } = linked.page.freshness
                    && providers.sync.list_refresh_due(fetched_at)?
                {
                    linked.page.freshness = PrCacheFreshness::Stale {
                        fetched_at: Some(fetched_at),
                        reason: PrStaleReason::Expired,
                    };
                }
                sync_listed_pull_requests(&providers.sync, &linked.page.items).await?;
            }
            Ok(loaded)
        })
    }

    pub fn stored_repository_pull_requests(
        &self,
        path: PathBuf,
        state: Option<PrQueryState>,
    ) -> RuntimeFuture<Option<RepositoryPullRequests>> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let environment = providers?.environment;
            let source = repository_source(&session, path).await?;
            stored_repository_pull_requests(&environment, source, state).await
        })
    }

    pub fn repository_pull_requests_page(
        &self,
        repository: ProviderRepository,
        state: Option<PrQueryState>,
        page: u32,
    ) -> RuntimeFuture<PrPageResponse> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            let listed = load_repository_pull_requests_page(
                &providers.environment,
                &repository,
                state,
                page,
            )
            .await?;
            sync_listed_pull_requests(&providers.sync, &listed.items).await?;
            Ok(listed)
        })
    }

    pub fn stored_pull_request(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<NormalizedPullRequest> {
        self.on_providers(move |providers| async move {
            stored_pull_request(&providers?.environment, &repository, number).await
        })
    }

    pub fn outbox_entries(
        &self,
        connection_id: String,
        repository_remote_id: String,
        number: u64,
    ) -> RuntimeFuture<Vec<OutboxEntry>> {
        self.on_providers(move |providers| async move {
            load_outbox_entries(
                &providers?.environment,
                &connection_id,
                &repository_remote_id,
                number,
            )
            .await
        })
    }

    pub fn resolve_outbox(
        &self,
        connection_id: String,
        repository_remote_id: String,
        operation: PullRequestSnapshotOperation,
    ) -> RuntimeFuture<OutboxEntry> {
        let scheduler = self.session.scheduler();
        self.on_providers(move |providers| async move {
            let providers = providers?;
            resolve_outbox_operation(
                &providers.environment,
                scheduler,
                providers.open_reviews(),
                &connection_id,
                &repository_remote_id,
                operation,
            )
            .await
        })
    }

    pub fn offline_marks(
        &self,
        repository: ProviderRepository,
    ) -> RuntimeFuture<RepositoryOfflineMarks> {
        self.on_providers(move |providers| async move {
            load_offline_marks(
                &providers?.environment,
                vec![(repository.connection_id, repository.remote_id)],
            )
            .await
        })
    }

    pub fn release_offline(&self, set: OfflineSet) -> RuntimeFuture<OfflineRelease> {
        self.on_providers(move |providers| async move {
            release_offline_set(&providers?.environment, set).await
        })
    }

    pub fn take_offline(&self, set: OfflineSet) -> RuntimeFuture<OfflineReport> {
        let scheduler = self.session.scheduler();
        self.on_providers(move |providers| async move {
            let providers = providers?;
            let environment = providers.environment.clone();
            let syncer =
                provider_offline_syncer(scheduler, &environment, providers.open_reviews())?;
            take_offline_set(&environment, &syncer, set).await
        })
    }

    pub fn viewer_teams(&self) -> RuntimeFuture<Vec<ConnectionViewerTeams>> {
        self.on_providers(move |providers| async move {
            load_stored_viewer_teams(&providers?.environment).await
        })
    }

    pub fn pr_views(&self, connection_id: String) -> RuntimeFuture<Option<AccountViews>> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let accounts = environment.provider().registered_inbox_accounts().await?;
            let Some(account) =
                accounts.into_iter().find(|account| account.connection_id == connection_id)
            else {
                return Ok(None);
            };
            let account_id = account.provider_account_id.as_str().to_owned();
            let page =
                list_saved_pr_views_impl(environment.store(), account_id.clone(), &SystemClock)
                    .await?;
            let last_sort_order = page
                .views
                .iter()
                .map(|view| view.sort_order)
                .chain(page.rejected.iter().map(|rejected| rejected.sort_order))
                .max();
            let views = page
                .views
                .into_iter()
                .filter(|view| view.origin == SavedPrViewOrigin::Custom)
                .collect();
            Ok(Some(AccountViews { account_id, views, last_sort_order }))
        })
    }

    pub fn save_pr_view(&self, account_id: String, input: SavedPrViewInput) -> RuntimeFuture<()> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            upsert_saved_pr_view_impl(environment.store(), account_id, input, &SystemClock)
                .await
                .map(|_| ())
        })
    }

    pub fn delete_pr_view(&self, account_id: String, id: String) -> RuntimeFuture<()> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            delete_saved_pr_view_impl(environment.store(), account_id, id).await
        })
    }

    pub fn cached_provider_issue_page(
        &self,
        path: PathBuf,
        cursor: Option<String>,
        state: ProviderIssueState,
    ) -> RuntimeFuture<Option<AgedIssuePage>> {
        let providers = self.providers.clone();
        run_on(&self.handle, async move {
            let Some(providers) = providers.filter(|_| !is_remote_path(&path)) else {
                return Ok(None);
            };
            let environment = &providers.environment;
            let Some((repository, page, kind)) =
                cached_provider_issue_page(environment, path, cursor, state).await?
            else {
                return Ok(None);
            };
            let stamp = stored_reads::load::<()>(
                environment.store(),
                environment.provider(),
                &repository,
                &StoredItem::IssueList(state),
            )
            .await?;
            let fetched = stamp.map(|stamp| stamp.fetched_at_millis);
            Ok(Some((repository, page, kind, fetched)))
        })
    }

    pub fn stored_provider_issue(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<Option<Stored<ProviderIssue>>> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            stored_reads::load(
                environment.store(),
                environment.provider(),
                &repository,
                &StoredItem::Issue(number),
            )
            .await
        })
    }

    pub fn provider_issue_page(
        &self,
        repository: ProviderRepository,
        cursor: Option<String>,
        state: ProviderIssueState,
        faults: CacheFaults,
    ) -> RuntimeFuture<ProviderIssuePage> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let refreshed =
                refresh_provider_issue_page(&environment, repository, cursor, state).await?;
            if let Some(error) = refreshed.cache_fault {
                report_fault(&faults, copy::STORED_COPY_WRITE_FAILED.as_str(), error)?;
            }
            Ok(refreshed.page)
        })
    }

    pub fn provider_issue_detail(
        &self,
        repository: ProviderRepository,
        number: u64,
        pages: mpsc::UnboundedSender<ProviderIssue>,
        faults: CacheFaults,
    ) -> RuntimeFuture<ProviderIssue> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let provider = environment.provider();
            let source = repository.clone();
            let issue = get_provider_issue_impl(provider.as_ref(), source, number, &move |issue| {
                pages.send(issue).map_err(|_| comment_pages_closed())
            })
            .await?;
            if let Err(error) = stored_reads::keep(
                environment.store(),
                provider,
                &repository,
                &StoredItem::Issue(number),
                &issue,
            )
            .await
            {
                report_fault(&faults, copy::STORED_COPY_WRITE_FAILED.as_str(), error)?;
            }
            Ok(issue)
        })
    }

    pub fn transition_provider_issue(
        &self,
        repository: ProviderRepository,
        number: u64,
        transition_id: String,
    ) -> RuntimeFuture<ProviderIssue> {
        self.on_provider(move |provider| async move {
            transition_provider_issue_impl(provider.as_ref(), repository, number, &transition_id)
                .await
        })
    }

    pub fn post_issue_comment(
        &self,
        request: ProviderIssueCommentRequest,
    ) -> RuntimeFuture<ProviderIssueCommentOutcome> {
        self.on_providers(move |providers| async move {
            post_provider_issue_comment(&providers?.environment, request).await
        })
    }

    pub fn linked_provider(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<(ProviderRepository, ProviderKind)>> {
        let providers = self.providers.clone();
        self.on_session(move |session| async move {
            let Some(providers) = providers else {
                return Ok(None);
            };
            let source = repository_source(&session, path).await?;
            live_or_stored_link(&providers.environment, source).await
        })
    }

    pub fn cached_account_emails(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<CachedAccountEmails>> {
        let providers = self.providers.clone();
        self.on_session(move |session| async move {
            let Some(providers) = providers else {
                return Ok(None);
            };
            let source = repository_source(&session, path).await?;
            let Some(repository) =
                stored_or_resolved_repository(&providers.environment, source).await?
            else {
                return Ok(None);
            };
            cached_account_emails(providers.cache, &repository).await
        })
    }

    pub fn linked_account_emails(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<EmailLoginsOutcome>> {
        let providers = self.providers.clone();
        self.on_session(move |session| async move {
            let Some(cache) = providers.as_ref().map(|providers| Arc::clone(&providers.cache))
            else {
                return Ok(None);
            };
            let Some((repository, connection)) =
                linked_connection(providers, repository_source(&session, path)).await?
            else {
                return Ok(None);
            };
            let identity = repository_identity(connection.adapter.scope(), &repository)?;
            refresh_account_emails(cache, &repository, &connection.adapter, &identity)
                .await
                .map(Some)
        })
    }

    pub fn provider_reference(
        &self,
        path: PathBuf,
        number: u64,
        merge_request: bool,
        named_repository: Option<String>,
    ) -> RuntimeFuture<ProviderReference> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let environment = providers?.environment;
            let lookup_reference = async {
                let source = repository_source(&session, path).await?;
                if let Some(named) = named_repository {
                    let repository = stored_or_resolved_repository(&environment, source.clone())
                        .await?
                        .ok_or(Error::RepositoryProviderNotLinked)?;
                    if !repository.full_path.eq_ignore_ascii_case(&named) {
                        let provider = environment.provider();
                        let connection =
                            provider.restored_connection(&repository.connection_id).await?;
                        let instance = connection.adapter.scope().instance();
                        let locator =
                            providers::contract::identity::RepositoryLocator::parse(&named)?;
                        let web_url = repository_browser_url(instance, &locator)?;
                        let urls = ReferenceUrls::new(instance.kind(), &web_url);
                        let url = if merge_request {
                            urls.merge_request(number)?
                        } else {
                            urls.issue(number)?
                        };
                        return Ok(ProviderReference::Link(url));
                    }
                }
                let cached =
                    cached_pull_request_reference(&environment, &source, number, merge_request)
                        .await?;
                if let Some(outcome) = cached {
                    return Ok(ProviderReference::Preview(Box::new(outcome)));
                }
                let repository = resolve_linked_repository(&environment, source)
                    .await?
                    .ok_or(Error::RepositoryProviderNotLinked)?;
                let provider = environment.provider();
                let outcome = get_provider_reference_impl(
                    provider.as_ref(),
                    repository,
                    number,
                    merge_request,
                )
                .await?;
                Ok(ProviderReference::Preview(Box::new(outcome)))
            };
            tokio::time::timeout(crate::theme::PROVIDER_REFERENCE_TIMEOUT, lookup_reference)
                .await
                .map_err(|_| Error::OperationTimedOut {
                operation: PROVIDER_REFERENCE_OPERATION,
                budget: crate::theme::PROVIDER_REFERENCE_TIMEOUT,
            })?
        })
    }

    pub fn commit_pull_requests(
        &self,
        path: PathBuf,
        commit_oid: String,
    ) -> RuntimeFuture<crate::model::CommitPullRequestsOutcome> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let environment = providers?.environment;
            let source = repository_source(&session, path).await?;
            let Some(repository) = resolve_linked_repository(&environment, source).await? else {
                return Ok(crate::model::CommitPullRequestsOutcome::NotConnected);
            };
            let account =
                environment.provider().connected_account_id(&repository.connection_id).await;
            let Some(account) = account else {
                return Ok(crate::model::CommitPullRequestsOutcome::NotConnected);
            };
            let outcome: CapabilityOutcome<CommitPullRequests> = core_commit_pull_requests(
                &environment,
                &account,
                repository.remote_id,
                &commit_oid,
            )
            .await?;
            Ok(crate::model::CommitPullRequestsOutcome::from(outcome))
        })
    }

    pub fn provider_review(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<ProviderReviewDetail> {
        self.on_provider(move |provider| async move {
            get_provider_review_files_impl(provider.as_ref(), repository, number).await
        })
    }

    pub fn provider_review_status(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<ProviderReviewStatus> {
        self.on_provider(move |provider| async move {
            get_provider_review_status_impl(provider.as_ref(), repository, number).await
        })
    }

    pub fn provider_review_comments(
        &self,
        repository: ProviderRepository,
        number: u64,
        pages: Option<mpsc::UnboundedSender<Vec<ProviderReviewComment>>>,
    ) -> RuntimeFuture<ProviderCommentPage> {
        self.on_provider(move |provider| async move {
            load_provider_review_comments_impl(
                provider.as_ref(),
                repository,
                number,
                &move |items| match &pages {
                    Some(pages) => pages.send(items).map_err(|_| comment_pages_closed()),
                    None => Ok(()),
                },
            )
            .await
        })
    }

    pub fn stored_review_comments(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<Vec<ProviderReviewComment>> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            let environment = &providers.environment;
            let account =
                environment.provider().connected_account_id(&repository.connection_id).await;
            match account {
                Some(account) => {
                    stored_review_comments(
                        environment.store(),
                        &account,
                        &repository.remote_id,
                        number,
                    )
                    .await
                }
                None => Ok(Vec::new()),
            }
        })
    }

    pub fn review_conversation(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> ConversationReads {
        let stored = self.stored_review_comments(repository.clone(), number);
        let live = self.provider_review_comments(repository, number, None);
        ConversationReads {
            stored: Box::pin(async move { conversation_comments(stored.await?) }),
            live: Box::pin(async move { conversation_comments(live.await?.items) }),
        }
    }

    pub fn write_provider_review_comment(
        &self,
        write: ProviderCommentWrite,
    ) -> RuntimeFuture<ProviderReviewReceipt> {
        self.on_provider(move |provider| async move {
            write_provider_review_comment_impl(provider.as_ref(), write).await
        })
    }

    pub fn provider_job_log(
        &self,
        repository: ProviderRepository,
        check_id: String,
        search_query: Option<String>,
    ) -> RuntimeFuture<ProviderJobLog> {
        self.on_provider(move |provider| async move {
            get_provider_job_log_impl(
                provider.as_ref(),
                ProviderJobLogRequest { repository, check_id, search_query },
            )
            .await
        })
    }

    pub fn open_review_stream(
        &self,
        repository: ProviderRepository,
        number: u64,
        priority: SnapshotPriority,
    ) -> RuntimeFuture<ReviewStream> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            let events = providers.sync.subscribe();
            let key = open_review_snapshot(&providers.environment, &repository, number).await?;
            providers.open_reviews.register(key.clone())?;
            providers.sync.prioritize(key.clone(), priority)?;
            Ok(ReviewStream { key, events })
        })
    }

    pub fn update_review_priority(
        &self,
        key: &PullRequestSnapshotKey,
        priority: SnapshotPriority,
    ) -> Result<()> {
        self.providers()?.sync.update_hint(key, priority)
    }

    pub fn close_review_stream(&self, key: &PullRequestSnapshotKey) -> Result<()> {
        let providers = self.providers()?;
        if providers.open_reviews.release(key)? {
            providers.sync.cancel(key)?;
        }
        Ok(())
    }

    pub fn subscribe_sync_events(&self) -> Option<broadcast::Receiver<SyncEvent>> {
        self.providers.as_ref().map(|providers| providers.sync.subscribe())
    }

    pub fn sync_state_events(&self) -> Result<[SyncEvent; 2]> {
        self.providers()?.sync.current_states()
    }

    pub fn open_reviews(&self) -> Result<Arc<OpenReviews>> {
        Ok(self.providers()?.open_reviews())
    }

    pub fn review_snapshot_files(
        &self,
        key: PullRequestSnapshotKey,
        head_oid: String,
    ) -> RuntimeFuture<Vec<ProviderChangedFile>> {
        self.on_providers(move |providers| async move {
            stored_files_at_head(providers?.environment.store(), key, head_oid).await
        })
    }

    pub fn review_snapshot_head(
        &self,
        key: PullRequestSnapshotKey,
    ) -> RuntimeFuture<Option<String>> {
        self.on_providers(move |providers| async move {
            let manifest = providers?.environment.store().read_pull_request_snapshot(key).await?;
            Ok(manifest.map(|manifest| manifest.head_oid))
        })
    }

    pub fn review_snapshot_commits(
        &self,
        key: PullRequestSnapshotKey,
        head_oid: String,
    ) -> RuntimeFuture<Option<Vec<CommitNode>>> {
        self.on_providers(move |providers| async move {
            commits_at_head(providers?.environment.store(), key, head_oid).await
        })
    }

    pub fn review_snapshot_checks(
        &self,
        key: PullRequestSnapshotKey,
    ) -> RuntimeFuture<Vec<ProviderCheck>> {
        self.on_providers(move |providers| async move {
            providers?.environment.store().read_pull_request_snapshot_bodies(key).await
        })
    }

    pub fn review_analysis_pages(
        &self,
        review: WorkspaceReview,
        progress: watch::Sender<Option<ReviewRepositoryProgress>>,
        pages: mpsc::UnboundedSender<ReviewAnalysisPage>,
    ) -> RuntimeFuture<ReviewAnalysisManifest> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let environment = providers?.environment;
            let store = environment.store();
            let provider = environment.provider();
            if let Some((scope, manifest)) =
                complete_review_analysis(&review, store, provider).await?
            {
                each_stored_page(store, &scope, &manifest, |page| forward_page(&pages, page))
                    .await?;
                return Ok(manifest);
            }
            let sink: ReviewProgressSink = Arc::new(move |update| {
                progress.send_replace(Some(update));
                Ok(())
            });
            let forwarded = Arc::new(AtomicUsize::new(0));
            let tap: ReviewPageSink = {
                let (pages, forwarded) = (pages.clone(), Arc::clone(&forwarded));
                Arc::new(move |page| {
                    let delivered = pages.send(page).is_ok();
                    forwarded.fetch_add(usize::from(delivered), Ordering::SeqCst);
                    Ok(())
                })
            };
            let manifest = start_review_analysis(
                review,
                app_data_dir()?,
                store,
                provider,
                session.repository_scope(),
                ReviewObservers { progress: sink, pages: Some(tap) },
            )
            .await?;
            if forwarded.load(Ordering::SeqCst) < manifest.stack_ids.len() {
                each_stored_page(store, &manifest.scope, &manifest, |page| {
                    forward_page(&pages, page)
                })
                .await?;
            }
            Ok(manifest)
        })
    }

    pub fn pull_request_issues(&self, target: ReviewTarget) -> RuntimeFuture<Vec<String>> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let scope = target_scope(&environment, target).await?;
            environment.store().list_pull_request_issues(scope).await
        })
    }

    pub fn set_pull_request_issue(
        &self,
        target: ReviewTarget,
        issue_key: String,
        linked: bool,
    ) -> RuntimeFuture<Vec<String>> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let scope = target_scope(&environment, target).await?;
            set_pull_request_issue(environment.store(), scope, &issue_key, linked).await
        })
    }

    pub fn review_marks_snapshot(
        &self,
        review: WorkspaceReview,
    ) -> RuntimeFuture<ReviewMarksSnapshot> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let store = environment.store();
            let provider = environment.provider();
            let scope = review_mark_scope(&review, store, provider).await?;
            let mut paths = HashMap::new();
            if let Some((analysis_scope, manifest)) =
                complete_review_analysis(&review, store, provider).await?
            {
                each_stored_page(store, &analysis_scope, &manifest, |page| {
                    paths.extend(page.files.into_iter().map(|file| (file.id, file.path)));
                    Ok(())
                })
                .await?;
            }
            let marks = list_review_marks_impl(store, provider, &review, scope.clone()).await?;
            Ok(ReviewMarksSnapshot { scope, paths, marks })
        })
    }

    pub fn set_review_marks(
        &self,
        review: WorkspaceReview,
        scope: ReviewAnalysisScope,
        changes: Vec<MarkChange>,
    ) -> RuntimeFuture<ReviewMarkSet> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let (store, provider) = (environment.store(), environment.provider());
            let mut marks = None;
            for (node_id, reviewed) in changes {
                let request =
                    ReviewMarkRequest { review: review.clone(), scope: scope.clone(), node_id };
                marks = Some(if reviewed {
                    set_review_mark_impl(store, provider, request).await?
                } else {
                    clear_review_mark_impl(store, provider, request).await?
                });
            }
            match marks {
                Some(marks) => Ok(marks),
                None => list_review_marks_impl(store, provider, &review, scope).await,
            }
        })
    }

    pub fn queue_provider_review(
        &self,
        request: ProviderReviewSubmit,
    ) -> RuntimeFuture<(String, String)> {
        self.on_providers(move |providers| async move {
            queue_review_submission(&providers?.environment, request).await
        })
    }

    pub fn replay_pull_request_outbox(
        &self,
        repository: ProviderRepository,
        pull_request_id: String,
        number: u64,
    ) -> RuntimeFuture<ReplayReport> {
        self.on_providers(move |providers| async move {
            replay_pull_request_outbox(
                &providers?.environment,
                repository,
                &pull_request_id,
                number,
            )
            .await
        })
    }

    pub fn merge_options(
        &self,
        row: &crate::model::PullRequestRowView,
    ) -> RuntimeFuture<shared_types::provider::ProviderMergeOptions> {
        let repository = ReviewTarget::from_row(row).repository();
        let number = row.number;
        let head = row.head.as_ref().map(|head| head.oid.clone());
        self.on_provider(move |provider| async move {
            gitvane_core::provider_service::merge_options_on_provider(
                provider.as_ref(),
                repository?,
                number,
                &head.ok_or_else(|| shared_errors::Error::Validation {
                    reason: crate::copy::PR_ACTION_NO_HEAD.to_owned(),
                })?,
            )
            .await
        })
    }

    pub fn reviewer_candidates(
        &self,
        row: &crate::model::PullRequestRowView,
        query: String,
    ) -> RuntimeFuture<Vec<shared_types::provider::ProviderReviewerCandidate>> {
        let repository = ReviewTarget::from_row(row).repository();
        self.on_provider(move |provider| async move {
            gitvane_core::provider_service::reviewer_candidates_on_provider(
                provider.as_ref(),
                repository?,
                &query,
            )
            .await
        })
    }

    pub fn pull_request_action(
        &self,
        request: ProviderPullRequestActionRequest,
    ) -> RuntimeFuture<ProviderPullRequestActionReceipt> {
        self.on_provider(move |provider| async move {
            run_provider_pull_request_action_impl(provider.as_ref(), request).await
        })
    }

    pub fn checkout_pull_request(
        &self,
        path: PathBuf,
        target: PullRequestCheckoutTarget,
    ) -> RuntimeFuture<PullRequestCheckedOut> {
        let providers = self.providers();
        self.on_session(move |session| async move {
            let provider = Arc::clone(providers?.environment.provider());
            pull_request_checkout::check_out_pull_request(session, provider, path, target).await
        })
    }

    pub fn switch_with_changes(
        &self,
        path: PathBuf,
        request: SwitchWithChangesRequest,
    ) -> RuntimeFuture<SwitchWithChangesOutcome> {
        self.on_session(move |session| async move {
            session
                .mutate(path, MutationOperation::SwitchWithChanges { request })
                .await?
                .into_switch_with_changes()
        })
    }

    pub fn provider_issue_url(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<String> {
        self.on_provider(move |provider| async move {
            provider_issue_browser_url_impl(provider.as_ref(), repository, number).await
        })
    }

    pub fn review_browser_url(
        &self,
        connection_id: String,
        remote_id: String,
        number: u64,
    ) -> RuntimeFuture<String> {
        self.on_provider(move |provider| async move {
            change_request_browser_url_impl(provider.as_ref(), connection_id, remote_id, number)
                .await
        })
    }

    pub fn create_local_pull_request(
        &self,
        path: PathBuf,
        draft: LocalPullRequestDraft,
    ) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            let id = LocalPullRequestId::new(format!(
                "{LOCAL_PR_ID_PREFIX}{}",
                store::RecordId::generate()?.as_str()
            ));
            let request = CreateLocalPullRequestRequest {
                repository_path: repository_text(&path)?.to_owned(),
                id,
                title: draft.title,
                base: LocalPullRequestSource::Branch { name: draft.base },
                head: LocalPullRequestSource::Branch { name: draft.head },
            };
            let outcome = session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
                    local_review_quality::create(
                        &canonical,
                        request,
                        GitEnvironmentPolicy::ScrubInherited,
                    )
                })
                .await?;
            match outcome {
                LocalPullRequestCreateOutcome::Created { .. } => Ok(()),
                LocalPullRequestCreateOutcome::Refused { reason } => {
                    Err(Error::Validation { reason: create_refusal(&reason).to_owned() })
                }
            }
        })
    }

    pub fn sync_repository_pull_requests(
        &self,
        repository: ProviderRepository,
        progress: Option<SyncProgressSender>,
        mode: ProviderRequestMode,
    ) -> RuntimeFuture<PrSyncSummary> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            let sync = sync_repository_pull_requests(&providers.environment, repository, progress);
            mode.run(sync).await
        })
    }

    pub fn replay_repository_outbox(
        &self,
        repository: ProviderRepository,
        provider_account_id: String,
    ) -> RuntimeFuture<ReplayReport> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            replay_repository_outbox(&providers.environment, repository, &provider_account_id).await
        })
    }

    pub fn repository_ci_insights(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<CiInsights> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            repository_ci_insights(&providers.environment, &providers.cache, repository, number)
                .await
        })
    }

    pub fn repository_deployed_preview(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> RuntimeFuture<Option<DeployedPreview>> {
        self.on_providers(move |providers| async move {
            deployed_preview(providers?.environment.provider(), &repository, number).await
        })
    }
}
