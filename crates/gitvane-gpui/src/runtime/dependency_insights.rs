use crate::copy;
use std::ops::RangeInclusive;

use super::*;

const DEPENDENCY_PROJECTION_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(150);

impl RepositoryRuntime {
    pub fn dependency_summary(
        &self,
        path: PathBuf,
        head: String,
        base: Option<String>,
        paths: Vec<String>,
    ) -> RuntimeFuture<DependencyDiffSummary> {
        let source = self.dependencies.clone();
        self.on_session(move |session| async move {
            let (source, settings) = summary_context(source).await?;
            let read = |operation| session.load(path.clone(), operation);
            let directory = &source.directory;
            let after = diff_summary(&read, &path, &head, &paths, directory, &settings).await?;
            let Some(base) = base else {
                return Ok(after);
            };
            let before = diff_summary(&read, &path, &base, &paths, directory, &settings).await?;
            after.compare_with(before.insights)
        })
    }

    pub fn period_dependency_summary(
        &self,
        path: PathBuf,
        period: RangeInclusive<i64>,
    ) -> RuntimeFuture<Option<DependencyDiffSummary>> {
        let source = self.dependencies.clone();
        self.on_session_read(move |session| async move {
            let (source, settings) = summary_context(source).await?;
            let read = |operation| session.load(path.clone(), operation);
            period_summary(&read, &path, period, &source.directory, &settings).await
        })
    }

    pub fn working_dependency_summary(
        &self,
        path: PathBuf,
        paths: Vec<String>,
    ) -> RuntimeFuture<DependencyDiffSummary> {
        let source = self.dependencies.clone();
        self.on_session(move |session| async move {
            let (source, settings) = summary_context(source).await?;
            let directory = &source.directory;
            let after = working_tree_summary(&path, &paths, directory, &settings).await?;
            let read = |operation| session.load(path.clone(), operation);
            let base = WORKING_BASE_REVISION;
            let before = diff_summary(&read, &path, base, &paths, directory, &settings).await?;
            after.compare_with(before.insights)
        })
    }

    pub fn dependency_detail(
        &self,
        request: DependencyDetailRequest,
    ) -> RuntimeFuture<DependencyDetail> {
        let source = self.dependency_source();
        self.on_session_read(move |session| async move {
            let source = source?;
            let read = |operation| session.load(request.path.clone(), operation);
            inventory_detail(
                &read,
                &source.store,
                InventoryDetailRequest {
                    repository: &request.path,
                    directory: &source.directory,
                    manifest: &request.manifest,
                    head: request.head,
                    base: request.base,
                    scan: request.scan,
                    loaded: request.loaded,
                },
            )
            .await
        })
    }

    pub fn dependency_inventory(
        &self,
        path: PathBuf,
        head: String,
    ) -> RuntimeFuture<(MatchedInventory, MatchedInventory)> {
        let source = self.dependency_source();
        self.on_session(move |session| async move {
            let source = source?;
            let read = |operation| session.load(path.clone(), operation);
            let listed = listed_inventory(&read, &source.store, head).await?;
            Ok((listed.clone(), listed))
        })
    }

    pub fn stored_dependency_inventory(
        &self,
        path: PathBuf,
        head: String,
    ) -> RuntimeFuture<Option<MatchedInventory>> {
        let source = self.dependency_source();
        let cache = self.cache_engine().filter(|_| !is_remote_path(&path));
        run_on(&self.handle, async move {
            let source = source?;
            let Some(cache) = cache else { return Ok(None) };
            stored_inventory(&source.store, &source.directory, cache, path, head).await
        })
    }

    pub fn dependency_matching(
        &self,
        path: PathBuf,
        listed: MatchedInventory,
    ) -> RuntimeFuture<MatchedInventory> {
        let source = self.dependency_source();
        self.on_session(move |session| async move {
            let source = source?;
            let read = |operation| session.load(path.clone(), operation);
            matched_inventory(&read, &source.store, &source.directory, listed).await
        })
    }

    pub fn dependency_policies(&self, path: &Path) -> RuntimeFuture<DependencyPolicyState> {
        let source = self.dependency_source();
        let common = self.common_directory(path);
        run_on(&self.handle, async move {
            let source = source?;
            let common = common?;
            let store = Arc::clone(&source.store);
            run_blocking(DEPENDENCY_OPERATION, move || read_policies(&store, &common)).await
        })
    }

    pub fn dependency_policy_update(
        &self,
        path: &Path,
        change: PolicyChange,
        today: i64,
    ) -> RuntimeFuture<PolicyOutcome> {
        let source = self.dependency_source();
        let common = self.common_directory(path);
        run_on(&self.handle, async move {
            let source = source?;
            let common = common?;
            let store = Arc::clone(&source.store);
            run_blocking(DEPENDENCY_OPERATION, move || {
                dependency_policy::apply(&store, &common, change, today)
            })
            .await
        })
    }

    pub fn dependency_releases(
        &self,
        path: &Path,
        direct: Vec<DependencyInsight>,
        latest: Arc<AtomicU64>,
        generation: u64,
        source_of_releases: ReleaseSource,
        judged: Option<String>,
    ) -> RuntimeFuture<ReleaseFetch> {
        let source = self.dependency_source();
        let common = self.common_directory(path);
        let session = Arc::clone(&self.session);
        let path = path.to_path_buf();
        let cache = self.cache_engine();
        run_on(&self.handle, async move {
            let source = source?;
            let common = common?;
            if cache.is_none() && matches!(source_of_releases, ReleaseSource::Cache) {
                return Ok(ReleaseFetch::Offline);
            }
            let transport = match source_of_releases {
                ReleaseSource::Cache => None,
                ReleaseSource::Registry => {
                    Some(RegistryReleaseTransport::new(ReqwestReleaseHttp::new()?))
                }
            };
            let lookup = match &transport {
                Some(transport) => ReleaseLookup::Network(transport),
                None => ReleaseLookup::Cached,
            };
            let store = Arc::clone(&source.store);
            let policies = {
                let store = Arc::clone(&store);
                run_blocking(DEPENDENCY_RELEASE_OPERATION, move || read_policies(&store, &common))
                    .await?
            };
            let mut fetch = fetch_release_rows(
                &direct,
                &policies,
                cache.as_deref(),
                lookup,
                || {
                    let store = Arc::clone(&store);
                    async move {
                        run_blocking(DEPENDENCY_RELEASE_OPERATION, move || {
                            configured_settings(&store)
                        })
                        .await
                    }
                },
                || {
                    if latest.load(Ordering::SeqCst) == generation {
                        Ok(())
                    } else {
                        Err(Error::JobCancelled {
                            query_key: DEPENDENCY_RELEASE_OPERATION.to_owned(),
                            sequence: 0,
                            reason: copy::DEPENDENCY_RELEASE_SUPERSEDED.to_owned(),
                            cause: JobCancellationCause::SupersededByNewerRequest,
                        })
                    }
                },
            )
            .await?;
            if let Some(revision) = judged {
                let read = |operation| session.load(path.clone(), operation);
                judge_release_licenses(&read, &revision, &mut fetch).await;
            }
            Ok(fetch)
        })
    }

    pub fn dependency_compare(
        &self,
        path: PathBuf,
        base: String,
        head: String,
    ) -> RuntimeFuture<DependencyCompareOutcome> {
        let source = self.dependency_source();
        let cache = self.cache_engine();
        self.on_session(move |session| async move {
            let source = source?;
            let read = |operation| session.load(path.clone(), operation);
            let (store, directory) = (&source.store, &source.directory);
            let registry = RegistryReleaseTransport::new(ReqwestReleaseHttp::new()?);
            compare_inventories(&read, store, directory, cache, base, head, &registry).await
        })
    }

    pub fn dependency_licence(
        &self,
        path: PathBuf,
        head: String,
        identity: DependencyIdentity,
        version: String,
    ) -> RuntimeFuture<Option<InstalledLicense>> {
        let source = self.dependency_source();
        let cache = self.cache_engine();
        self.on_session_read(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            let registry = RegistryReleaseTransport::new(ReqwestReleaseHttp::new()?);
            let source = source?;
            let (store, cache) = (&source.store, cache.as_deref());
            installed_license(&read, store, cache, &head, &identity, &version, &registry).await
        })
    }

    pub fn dependency_origin(
        &self,
        path: PathBuf,
        head: String,
        identity: DependencyIdentity,
    ) -> RuntimeFuture<DependencyOriginOutcome> {
        self.on_session_read(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            fetch_dependency_origin(&read, DependencyRevision::try_new(head)?, identity).await
        })
    }

    pub fn dependency_tree_projection<T: Send + 'static>(
        &self,
        typing: bool,
        project: impl FnOnce() -> shared_errors::Result<T> + Send + 'static,
    ) -> RuntimeFuture<T> {
        run_on(&self.handle, async move {
            if typing {
                tokio::time::sleep(DEPENDENCY_PROJECTION_DEBOUNCE).await;
            }
            run_blocking(DEPENDENCY_OPERATION, project).await
        })
    }

    pub fn dependency_tree<T: Send + 'static>(
        &self,
        path: PathBuf,
        head: String,
        manifest: String,
        prepare: impl FnOnce(shared_types::DependencyTreeView) -> shared_errors::Result<T>
        + Send
        + 'static,
    ) -> RuntimeFuture<T> {
        self.on_session_read(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            let tree =
                fetch_dependency_tree(&read, DependencyRevision::try_new(head)?, manifest).await?;
            run_blocking(DEPENDENCY_OPERATION, move || prepare(tree)).await
        })
    }

    pub fn dependency_explore(
        &self,
        path: PathBuf,
        head: String,
        identity: DependencyIdentity,
        kind: ExploreKind,
    ) -> RuntimeFuture<ExploreData> {
        self.on_session_read(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            let revision = DependencyRevision::try_new(head)?;
            Ok(match kind {
                ExploreKind::Tree => ExploreData::Tree(Arc::new(
                    fetch_dependency_tree(&read, revision, identity.manifest_path).await?,
                )),
                ExploreKind::Paths => {
                    ExploreData::Paths(fetch_dependency_paths(&read, revision, identity).await?)
                }
                ExploreKind::Locations => ExploreData::Locations(
                    fetch_dependency_locations(&read, revision, identity).await?,
                ),
                ExploreKind::Usages => ExploreData::Usages(
                    fetch_dependency_usages(
                        &read,
                        DependencyUsageQuery {
                            revision: Some(revision.as_str().to_owned()),
                            identity,
                            roots: Vec::new(),
                        },
                    )
                    .await?,
                ),
            })
        })
    }

    pub fn dependency_bump_plan(
        &self,
        path: PathBuf,
        head: String,
        identity: DependencyIdentity,
        target: BumpTarget,
    ) -> RuntimeFuture<DependencyBumpPlan> {
        self.on_session(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            fetch_dependency_bump_plan(&read, DependencyRevision::try_new(head)?, identity, target)
                .await
        })
    }

    pub fn dependency_bump_apply(
        &self,
        path: PathBuf,
        plan: DependencyBumpPlan,
    ) -> RuntimeFuture<usize> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session
                .mutate(path, MutationOperation::WriteDependencyBump { plan })
                .await?
                .into_write_dependency_bump()
        })
    }

    pub fn dependency_corpus_refresh(
        &self,
        stop: watch::Receiver<bool>,
        events: mpsc::UnboundedSender<CorpusRefreshEvent>,
    ) -> RuntimeFuture<()> {
        let source = self.dependency_source();
        run_on(&self.handle, async move {
            let source = source?;
            let sync = AdvisoryCorpusSync::default();
            let load_settings = || {
                let store = Arc::clone(&source.store);
                run_blocking(DEPENDENCY_SYNC_OPERATION, move || configured_settings(&store))
            };
            let announce = events.clone();
            let announcer: FirstRequestAnnouncer = Arc::new(move || {
                if announce.send(CorpusRefreshEvent::Syncing).is_err() {
                    tracing::warn!("{CORPUS_EVENTS_CLOSED}");
                }
            });
            let publisher = events.clone();
            let refresh = run_corpus_refresh(
                stop,
                &sync,
                source.directory.clone(),
                load_settings,
                || {
                    Ok(ReqwestAdvisoryTransport::new()?
                        .announcing_first_request(Arc::clone(&announcer)))
                },
                move |ecosystem, result| {
                    if publisher.send(CorpusRefreshEvent::Settled { ecosystem, result }).is_err() {
                        tracing::warn!("{CORPUS_EVENTS_CLOSED}");
                    }
                },
            );
            tokio::select! {
                () = refresh => Ok(()),
                () = events.closed() => Err(Error::Ipc { detail: CORPUS_EVENTS_CLOSED.to_owned() }),
            }
        })
    }

    pub fn dependency_sync_corpus(&self) -> RuntimeFuture<AdvisoryCorpusSyncOutcome> {
        let source = self.dependency_source();
        run_on(&self.handle, async move {
            let source = source?;
            let store = Arc::clone(&source.store);
            let settings =
                run_blocking(DEPENDENCY_SYNC_OPERATION, move || configured_settings(&store))
                    .await?;
            let request = SyncAdvisoryCorpusRequest {
                ecosystems: settings.enabled_ecosystems.clone(),
                budget_bytes: settings.corpus_budget_bytes,
                force: false,
            };
            let transport = ReqwestAdvisoryTransport::new()?;
            AdvisoryCorpusSync::default().sync(source.directory.clone(), request, &transport).await
        })
    }

    pub fn dependency_config_preview(
        &self,
        path: PathBuf,
        today: i64,
        advisory_packages: BTreeSet<String>,
    ) -> RuntimeFuture<ConfigPreview> {
        let source = self.dependency_source();
        let common = self.common_directory(&path);
        run_on(&self.handle, async move {
            let source = source?;
            let common = common?;
            run_blocking(DEPENDENCY_CONFIG_OPERATION, move || {
                dependency_config::preview(&source.store, &common, &path, today, advisory_packages)
            })
            .await
        })
    }

    pub fn dependency_config_write(
        &self,
        path: PathBuf,
        files: Vec<ProjectFileWrite>,
    ) -> RuntimeFuture<usize> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session
                .mutate(path, MutationOperation::WriteProjectConfig { files })
                .await?
                .into_write_project_config()
        })
    }
}
