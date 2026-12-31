use super::*;
use crate::copy;
use crate::model::CompareBasis;
use git_engine::LogFilter;

fn remote_workspace<'a>(
    session: &Arc<DashboardSession>,
    path: PathBuf,
    endpoint: &'a str,
) -> RemoteWorkspace<'a, SessionHost> {
    RemoteWorkspace {
        host: SessionHost { session: Arc::clone(session), path },
        store: session.store(),
        endpoint,
    }
}

impl RepositoryRuntime {
    pub fn graph_page(
        &self,
        path: PathBuf,
        request: PageRequest,
        clock: Option<StartupClock>,
    ) -> RuntimeFuture<GraphPage> {
        self.on_session(move |session| async move {
            let read = |operation: ReadOperation| {
                let name = operation.command_name();
                let loading = session.load(path.clone(), operation);
                async move {
                    let result = loading.await;
                    if let Some(clock) = clock {
                        clock.emit_read(name);
                    }
                    result
                }
            };
            let page = if session.repository_scope().lore_repository(&path)?.is_some() {
                let request = GraphPageRequest {
                    seed_filter: None,
                    pinned_sha: None,
                    cursor: request.cursor,
                    limit: request.limit,
                };
                read(ReadOperation::GraphPage { request }).await?.into_graph_page()?
            } else {
                index_page(
                    &read,
                    &session.index_progress(),
                    request.cursor.as_ref(),
                    request.limit,
                    request.pinned_sha.as_deref(),
                    request.seed_filter.as_ref(),
                )
                .await?
            };
            if let Some(clock) = clock {
                clock.emit_read(GRAPH_PAGE_DONE_OPERATION);
            }
            Ok(page)
        })
    }

    pub fn history_reorder_preflight(
        &self,
        path: PathBuf,
        branch_name: String,
    ) -> RuntimeFuture<HistoryReorderPreflight> {
        self.on_session(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            history_reorder_preflight(&read, branch_name).await
        })
    }

    pub fn reveal_commit(
        &self,
        path: PathBuf,
        revision: String,
        snapshot: Option<String>,
        pinned_sha: Option<String>,
        seed_filter: Option<GraphSeedFilter>,
    ) -> RuntimeFuture<(String, RevealOutcome)> {
        self.on_session(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            reveal_window(
                &read,
                &session.index_progress(),
                snapshot.as_deref(),
                &revision,
                pinned_sha.as_deref(),
                seed_filter.as_ref(),
            )
            .await
        })
    }

    pub fn with_repository_lease<T, Work, Pending>(
        &self,
        path: PathBuf,
        work: Work,
    ) -> impl Future<Output = Result<T>> + Send + 'static
    where
        T: Send + 'static,
        Work: FnOnce() -> Pending + Send + 'static,
        Pending: Future<Output = Result<T>> + Send + 'static,
    {
        let session = Arc::clone(&self.session);
        async move { session.with_repository_lease(path, work).await }
    }

    pub fn history_snapshot(
        &self,
        path: PathBuf,
        seed_filter: Option<GraphSeedFilter>,
    ) -> RuntimeFuture<String> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let read = |operation| session.load(path.clone(), operation);
            open_index(&read, seed_filter.as_ref()).await
        })
    }

    pub fn unreachable_commits(
        &self,
        path: PathBuf,
        shas: Vec<String>,
        seed_filter: Option<GraphSeedFilter>,
    ) -> RuntimeFuture<Vec<String>> {
        self.on_session(move |session| async move {
            let read = |operation| session.load(path.clone(), operation);
            unreachable_commits(&read, &session.index_progress(), &shas, seed_filter.as_ref()).await
        })
    }

    pub fn fill_lfs_pointers(&self, path: PathBuf, question: LfsQuestion) -> RuntimeFuture<usize> {
        self.on_session(move |session| async move {
            let repo_path = path_text(&path)?.to_owned();
            let fill = move || {
                run_blocking(LFS_FILL_OPERATION, move || {
                    git_engine::fill_lfs_pointers(
                        &repo_path,
                        GitEnvironmentPolicy::ScrubInherited,
                        Some(&question.files),
                        Some(question.permission),
                    )
                })
            };
            session.with_repository_lease(path, fill).await
        })
    }

    pub fn fill_remote_lfs_pointers(
        &self,
        path: PathBuf,
        files: Vec<LfsFile>,
        permission: Option<LfsPermission>,
        cancelled: Arc<AtomicBool>,
        bytes: Arc<AtomicU64>,
    ) -> RuntimeFuture<Vec<LeftPointer>> {
        let downloads = Arc::clone(&self.lfs_downloads);
        self.on_session(move |session| async move {
            let endpoint = path_text(&path)?.to_owned();
            let progress = RuntimeLfsProgress { cancelled, bytes };
            remote_workspace(&session, path, &endpoint)
                .fill_pointers(&downloads, files, permission.as_ref(), &progress)
                .await
        })
    }

    pub fn confirmed_lfs_address(&self, path: PathBuf) -> RuntimeFuture<Option<String>> {
        self.on_session(move |session| async move {
            let store = session.store();
            run_blocking(LFS_ADDRESS_OPERATION, move || {
                let known = store::confirmed_lfs_address(&store, path_text(&path)?)?;
                Ok(known.map(|known| known.address))
            })
            .await
        })
    }

    pub fn forget_lfs_address(&self, path: PathBuf) -> RuntimeFuture<bool> {
        self.on_session(move |session| async move {
            let store = session.store();
            run_blocking(LFS_ADDRESS_OPERATION, move || {
                store::forget_lfs_address(&store, path_text(&path)?)
            })
            .await
        })
    }

    pub fn download_lfs_object(
        &self,
        path: PathBuf,
        request: LfsDownloadRequest,
        cancelled: Arc<AtomicBool>,
        bytes: Arc<AtomicU64>,
    ) -> RuntimeFuture<LfsDownloadResult> {
        let downloads = Arc::clone(&self.lfs_downloads);
        self.on_session(move |session| async move {
            let repo_path = path_text(&path)?.to_owned();
            let progress = RuntimeLfsProgress { cancelled, bytes };
            if gitvane_core::remote_routing::is_remote(&repo_path)? {
                return remote_workspace(&session, path, &repo_path)
                    .download_object(&downloads, &request, &progress)
                    .await;
            }
            let common_directory = session.granted_common(&path)?;
            let store = session.store();
            let open_store: gitvane_core::stack_submission_session::StoreOpener =
                Box::new(move || Ok(Arc::clone(&store)));
            run_lfs_download(
                &downloads,
                open_store,
                common_directory,
                &repo_path,
                &request,
                &progress,
            )
            .await
        })
    }

    pub fn file_diff(
        &self,
        path: PathBuf,
        target: DiffTarget,
        file: String,
        ignore_whitespace: bool,
    ) -> RuntimeFuture<Vec<DiffFile>> {
        self.on_session_read(move |session| async move {
            Ok(vec![diff_of_file(&session, path, target, file, ignore_whitespace).await?])
        })
    }

    pub fn scoped_diff(
        &self,
        path: PathBuf,
        target: DiffTarget,
        read: DiffRead,
        ignore_whitespace: bool,
    ) -> RuntimeFuture<Vec<DiffFile>> {
        self.on_session_read(move |session| async move {
            match read {
                DiffRead::File(None) => return Ok(Vec::new()),
                DiffRead::File(Some(file)) => {
                    let read =
                        ReadOperation::DiffPath { target, path: file.clone(), ignore_whitespace };
                    let files = session.load(path, read).await?.into_diff_path()?;
                    let wanted = files.into_iter().find(|entry| {
                        [&entry.old_path, &entry.new_path]
                            .into_iter()
                            .flatten()
                            .any(|at| *at == file)
                    });
                    return Ok(wanted.into_iter().collect());
                }
                DiffRead::Everything if !ignore_whitespace => {
                    return session.load(path, ReadOperation::Diff { target }).await?.into_diff();
                }
                DiffRead::Everything => {}
            }
            let read = ReadOperation::DiffFiles { target: target.clone(), tracked_only: false };
            let summaries = session.load(path.clone(), read).await?.into_diff_files()?;
            let mut files = Vec::with_capacity(summaries.len());
            for summary in summaries {
                let file = summary
                    .new_path
                    .or(summary.old_path)
                    .ok_or_else(|| Error::Diff { detail: DIFF_SUMMARY_WITHOUT_PATH.to_owned() })?;
                files.push(
                    diff_of_file(&session, path.clone(), target.clone(), file, ignore_whitespace)
                        .await?,
                );
            }
            Ok(files)
        })
    }

    pub fn file_at_revision(
        &self,
        path: PathBuf,
        file: String,
        revision: String,
    ) -> RuntimeFuture<FileState> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let read = ReadOperation::FileAtRevision { path: file.clone(), revision };
            let bytes = session.load(path, read).await?.into_file_at_revision()?;
            run_blocking(PICTURE_OPERATION, move || Ok(FileState::read(&file, bytes))).await
        })
    }

    pub fn list_tree(
        &self,
        path: PathBuf,
        revision: String,
    ) -> RuntimeFuture<Vec<git_engine::TreeEntry>> {
        self.read_operation(
            path,
            ReadOperation::ListTree { revision, path: None, recursive: true },
            ReadResult::into_list_tree,
        )
    }

    pub fn grep_tree(
        &self,
        path: PathBuf,
        revision: String,
        pattern: String,
    ) -> RuntimeFuture<git_engine::GrepReport> {
        self.on_session(move |session| async move {
            let read = ReadOperation::GrepTree {
                pattern,
                revision: Some(revision),
                pathspecs: Vec::new(),
            };
            session.load(path, read).await?.into_grep_tree()
        })
    }

    pub fn compare_files(
        &self,
        path: PathBuf,
        old_sha: String,
        new_sha: String,
        limit: Option<String>,
        basis: CompareBasis,
    ) -> RuntimeFuture<RangeSummary> {
        self.on_session(move |session| async move {
            let old_sha = resolve_revision(&session, &path, old_sha).await?;
            let new_sha = resolve_revision(&session, &path, new_sha).await?;
            let ancestry = ReadOperation::IsAncestor {
                ancestor_sha: old_sha.clone(),
                descendant_sha: new_sha.clone(),
            };
            let (basis, old_sha) = match basis {
                CompareBasis::SinceSplit => {
                    let split = ReadOperation::ResolveMergeBase {
                        base_sha: old_sha.clone(),
                        head_sha: new_sha.clone(),
                    };
                    match session.load(path.clone(), split).await {
                        Ok(split) => (basis, split.into_resolve_merge_base()?),
                        Err(Error::RevisionNotFound { .. }) => (CompareBasis::Unrelated, old_sha),
                        Err(error) => return Err(error),
                    }
                }
                CompareBasis::Direct | CompareBasis::Unrelated => (basis, old_sha),
            };
            let target = DiffTarget::TreeToTree { old_sha, new_sha };
            let read = ReadOperation::DiffFiles { target: target.clone(), tracked_only: false };
            let (files, old_is_ancestor) =
                tokio::join!(session.load(path.clone(), read), session.load(path, ancestry));
            let mut files = files?.into_diff_files()?;
            let old_is_ancestor = old_is_ancestor.and_then(|read| read.into_is_ancestor());
            if let Some(limit) = limit {
                files.retain(|file| {
                    diff_path_matches(file.old_path.as_deref(), file.new_path.as_deref(), &limit)
                });
            }
            Ok(RangeSummary { basis, target, files, old_is_ancestor })
        })
    }

    pub fn branches_containing(
        &self,
        path: PathBuf,
        revision: String,
    ) -> ReadFuture<Vec<BranchRef>> {
        self.on_session_started(move |session| async move {
            session
                .load(path, ReadOperation::BranchesContaining { revision })
                .await?
                .into_branches()
        })
    }

    pub fn history_search(
        &self,
        path: PathBuf,
        request: HistorySearchRequest,
        found: HistoryHits,
    ) -> RuntimeFuture<HistorySearchOutcome> {
        self.on_session(move |session| async move {
            if let Some((base, head)) = commit_range(&request.pattern) {
                let base = resolve_revision(&session, &path, base.to_owned()).await?;
                let head = resolve_revision(&session, &path, head.to_owned()).await?;
                let range = LogFilter::default();
                return history_log(&session, path, vec![base], vec![head], range).await;
            }
            session.search_history(path, request, found).await
        })
    }

    pub fn filtered_history(
        &self,
        path: PathBuf,
        filter: LogFilter,
    ) -> RuntimeFuture<HistorySearchOutcome> {
        self.on_session_read(move |session| async move {
            let refs = session.load(path.clone(), ReadOperation::BranchRefs {}).await?;
            let head = session.load(path.clone(), ReadOperation::ResolveHeadCommit {}).await?;
            let mut tips: Vec<String> = refs
                .into_branches()?
                .into_iter()
                .map(|branch| branch.target_sha)
                .chain(head.into_resolve_head_commit()?)
                .collect();
            tips.sort();
            tips.dedup();
            history_log(&session, path, Vec::new(), tips, filter).await
        })
    }

    pub fn commit_files(
        &self,
        path: PathBuf,
        sha: String,
        parents: Vec<String>,
    ) -> RuntimeFuture<Vec<DiffFileSummary>> {
        self.on_session(move |session| async move {
            let target = commit_diff_target(&sha, &parents);
            session
                .load(path, ReadOperation::DiffFiles { target, tracked_only: false })
                .await?
                .into_diff_files()
        })
    }

    pub fn commit_stats(
        &self,
        path: PathBuf,
        sha: String,
        parents: Vec<String>,
    ) -> ReadFuture<Vec<DiffFileStats>> {
        self.diff_stats(path, commit_diff_target(&sha, &parents), Vec::new())
    }

    pub fn diff_stats(
        &self,
        path: PathBuf,
        target: DiffTarget,
        paths: Vec<String>,
    ) -> ReadFuture<Vec<DiffFileStats>> {
        self.on_session_started(move |session| async move {
            session
                .load(path, ReadOperation::DiffStats { target, paths, tracked_only: false })
                .await?
                .into_diff_stats()
        })
    }

    pub fn file_history(
        &self,
        path: PathBuf,
        request: InspectionRequest,
    ) -> ReadFuture<Vec<FileHistoryEntry>> {
        self.on_session_started(move |session| async move {
            let InspectionRequest { path: file, revision, .. } = request;
            session
                .load(path, ReadOperation::FileHistory { path: file, revision: Some(revision) })
                .await?
                .into_file_history()
        })
    }

    pub fn file_blame(&self, path: PathBuf, request: InspectionRequest) -> ReadFuture<FileBlame> {
        self.on_session_started(move |session| async move {
            let InspectionRequest { path: file, revision, .. } = request;
            session
                .load(path, ReadOperation::FileBlame { path: file, revision: Some(revision) })
                .await?
                .into_file_blame()
        })
    }

    pub fn last_status(&self, path: PathBuf) -> RuntimeFuture<Option<store::LastStatus>> {
        let store = self.session.store();
        self.blocking(LAST_STATUS_OPERATION, move || {
            workspace_runtime::last_status::known(&store, &path)
        })
    }

    pub fn remember_status(&self, path: PathBuf, status: RepositoryStatus) -> RuntimeFuture<()> {
        let store = self.session.store();
        self.blocking(LAST_STATUS_OPERATION, move || {
            workspace_runtime::last_status::remember(&store, &path, status)
        })
    }

    pub fn status(
        &self,
        path: PathBuf,
        lane: JobLane,
        request: StatusRequest,
    ) -> ReadFuture<RepositoryStatus> {
        self.on_session_started(move |session| async move {
            retry_superseded(|| {
                let session = Arc::clone(&session);
                let path = path.clone();
                let request = request.clone();
                Box::pin(async move {
                    match request {
                        StatusRequest::Passive => session.read_status(path, lane).await,
                        StatusRequest::Explicit => session.read_refreshing_status(path, lane).await,
                        StatusRequest::Named { previous, paths, merged } => {
                            let (status, kept) =
                                session.read_named_status(path, lane, previous, paths).await?;
                            merged.store(kept, Ordering::Release);
                            Ok(status)
                        }
                    }
                })
            })
            .await
        })
    }

    pub fn worktree_states(
        &self,
        path: PathBuf,
        paths: Vec<String>,
    ) -> ReadFuture<Vec<WorktreeStateRead>> {
        self.on_session_started(move |session| async move {
            local_path(&path)?;
            session
                .read(path, ReadOperation::WorktreeStates { paths })
                .await?
                .into_get_worktree_states()
        })
    }

    pub fn working_diff(&self, path: PathBuf, target: DiffTarget) -> RuntimeFuture<Vec<DiffFile>> {
        self.on_session_read(move |session| async move {
            session.load(path, ReadOperation::Diff { target }).await?.into_diff()
        })
    }

    pub fn open_workdir_file(
        &self,
        path: PathBuf,
        file: String,
        action: WorkdirFileAction,
    ) -> RuntimeFuture<()> {
        self.blocking(WORKDIR_FILE_OPERATION, move || {
            let repository = repository_text(&path)?;
            match action {
                WorkdirFileAction::Open => open_workdir_file(repository, &file, open_in_system),
                WorkdirFileAction::Reveal => {
                    reveal_workdir_file(repository, &file, reveal_in_system)
                }
            }
        })
    }

    pub fn working_file(&self, path: PathBuf, file: String) -> RuntimeFuture<WorkingFileRead> {
        self.read_operation(
            path,
            ReadOperation::WorkingFile { path: file },
            ReadResult::into_working_file,
        )
    }

    pub fn save_working_file(
        &self,
        path: PathBuf,
        request: WorkingFileSaveRequest,
    ) -> RuntimeFuture<WorkingFileSave> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session
                .mutate(path, MutationOperation::SaveWorkingFile { request })
                .await?
                .into_save_working_file()
        })
    }

    pub fn apply_suggestion(
        &self,
        path: PathBuf,
        request: SuggestionApplyRequest,
    ) -> RuntimeFuture<WorkingFileSave> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session
                .mutate(path, MutationOperation::ApplySuggestion { request })
                .await?
                .into_apply_suggestion()
        })
    }

    pub fn diff_context(
        &self,
        path: PathBuf,
        request: DiffContextRequest,
    ) -> RuntimeFuture<Vec<DiffLine>> {
        self.read_operation(
            path,
            ReadOperation::DiffContext { request },
            ReadResult::into_diff_context,
        )
    }

    pub fn diff_sources(
        &self,
        path: PathBuf,
        requests: Vec<SourceRequest>,
    ) -> RuntimeFuture<ParsedSources> {
        self.on_session(move |session| async move {
            let mut texts = Vec::with_capacity(requests.len());
            for SourceRequest { key, language, origin } in requests {
                let text = source_text(&session, path.clone(), origin).await;
                if !matches!(text, Err(Error::RevisionNotFound { .. })) {
                    texts.push((key, language, text));
                }
            }
            run_blocking(HIGHLIGHT_OPERATION, move || {
                let parse = |(key, language, text): (String, _, Result<Option<String>>)| {
                    let source =
                        text.map(|text| text.and_then(|text| SourceSyntax::parse(language, &text)));
                    (key, source)
                };
                Ok(texts.into_iter().map(parse).collect())
            })
            .await
        })
    }

    pub fn diff_table(
        &self,
        path: PathBuf,
        request: TableRequest,
    ) -> RuntimeFuture<Arc<TableSheet>> {
        self.on_session(move |session| async move {
            let before = table_text(&session, &path, request.before.as_ref()).await?;
            let after = table_text(&session, &path, request.after.as_ref()).await?;
            run_blocking(TABLE_OPERATION, move || {
                let refused = Error::Validation { reason: copy::TABLE_REFUSED.to_owned() };
                request.sheet(before, after).ok_or(refused)
            })
            .await
        })
    }

    fn preview<T: Send + 'static>(
        &self,
        path: PathBuf,
        operation: ReadOperation,
        wanted: Weak<()>,
        loading: T,
        draw: impl FnOnce(ReadResult) -> Result<T> + Send + 'static,
    ) -> RuntimeFuture<T> {
        self.on_session(move |session| async move {
            let slot = PICTURE_SLOTS
                .acquire()
                .await
                .map_err(|error| Error::Validation { reason: error.to_string() })?;
            if wanted.strong_count() == 0 {
                return Ok(loading);
            }
            let read = session.load(path, operation).await?;
            run_blocking(PICTURE_OPERATION, move || {
                let _slot = slot;
                draw(read)
            })
            .await
        })
    }

    pub fn image_blob(
        &self,
        path: PathBuf,
        PictureId { oid, drawing }: PictureId,
        wanted: Weak<()>,
        renderer: SvgRenderer,
    ) -> RuntimeFuture<LoadedImage> {
        let loading = (ImagePreview::Notice(ImageNotice::Loading), None);
        self.preview(path, ReadOperation::ImageBlob { oid }, wanted, loading, move |read| {
            Ok(image_preview(read.into_image_blob()?, drawing, renderer))
        })
    }

    pub fn uasset_summary(
        &self,
        path: PathBuf,
        source: shared_types::DiffBlob,
        wanted: Weak<()>,
        renderer: SvgRenderer,
    ) -> RuntimeFuture<(UassetPreview, Option<Error>)> {
        let loading = (UassetPreview::Loading, None);
        self.preview(path, ReadOperation::UassetSummary { source }, wanted, loading, move |read| {
            Ok(uasset_preview(read.into_uasset_summary()?, renderer))
        })
    }

    pub fn sound_blob(
        &self,
        path: PathBuf,
        source: shared_types::DiffBlob,
        wanted: Weak<()>,
        renderer: SvgRenderer,
    ) -> RuntimeFuture<(SoundPreview, Option<Error>)> {
        let (runtime, file, blob) = (self.clone(), path.clone(), source.clone());
        let samples: SoundSamples =
            Arc::new(move || runtime.sound_samples(file.clone(), blob.clone()));
        let loading = (SoundPreview::Loading, None);
        self.preview(path, ReadOperation::SoundBlob { source }, wanted, loading, move |read| {
            Ok(sound_preview(read.into_sound_blob()?, samples, renderer))
        })
    }

    fn sound_samples(
        &self,
        path: PathBuf,
        source: shared_types::DiffBlob,
    ) -> RuntimeFuture<PcmSound> {
        self.on_session(move |session| async move {
            let read = session.load(path, ReadOperation::SoundBlob { source }).await?;
            let blob = read.into_sound_blob()?;
            run_blocking(PICTURE_OPERATION, move || sound_samples(blob)).await
        })
    }

    pub fn review_file_diff(
        &self,
        path: PathBuf,
        base_oid: String,
        head_oid: String,
        file: String,
        previous_path: Option<String>,
    ) -> RuntimeFuture<Option<DiffFile>> {
        self.read_operation(
            path,
            ReadOperation::ReviewFileDiff { base_oid, head_oid, path: file, previous_path },
            ReadResult::into_review_file_diff,
        )
    }

    pub fn review_files(
        &self,
        path: PathBuf,
        base_oid: String,
        head_oid: String,
    ) -> RuntimeFuture<Vec<LocalReviewFile>> {
        self.read_operation(
            path,
            ReadOperation::ReviewFiles { base_oid, head_oid },
            ReadResult::into_review_files,
        )
    }

    pub(super) fn blocking<T: Send + 'static>(
        &self,
        label: &'static str,
        work: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> RuntimeFuture<T> {
        run_on(&self.handle, run_blocking(label, work))
    }

    pub fn read_patch_file(&self, source: PathBuf) -> RuntimeFuture<String> {
        self.blocking(READ_PATCH_OPERATION, move || {
            let refuse = |detail: String| Error::Repo {
                operation: READ_PATCH_OPERATION,
                path: Some(source.clone()),
                detail,
            };
            let file = std::fs::File::open(&source).map_err(|error| refuse(error.to_string()))?;
            if !file.metadata().map_err(|error| refuse(error.to_string()))?.is_file() {
                return Err(refuse(PATCH_FILE_NOT_REGULAR.to_owned()));
            }
            let mut text = String::new();
            let read = file
                .take(git_engine::MAX_PATCH_BYTES as u64 + 1)
                .read_to_string(&mut text)
                .map_err(|error| refuse(error.to_string()))?;
            if read > git_engine::MAX_PATCH_BYTES {
                return Err(refuse(PATCH_FILE_TOO_LARGE.to_owned()));
            }
            Ok(text)
        })
    }

    pub fn unmerged_branches(
        &self,
        path: PathBuf,
        names: Vec<String>,
    ) -> RuntimeFuture<Vec<String>> {
        self.on_session(move |session| async move {
            session
                .load(path, ReadOperation::UnmergedBranches { names })
                .await?
                .into_unmerged_branches()
        })
    }

    pub fn head_oid(&self, path: PathBuf) -> RuntimeFuture<String> {
        self.revision_oid(path, HEAD_REVISION.to_owned())
    }

    pub fn revision_oid(&self, path: PathBuf, revision: String) -> RuntimeFuture<String> {
        self.on_session(
            move |session| async move { resolve_revision(&session, &path, revision).await },
        )
    }

    pub fn submodule_history(
        &self,
        path: PathBuf,
        submodule_path: String,
        head: String,
        limit: u32,
    ) -> RuntimeFuture<SubmodulePage> {
        self.on_session(move |session| async move {
            let refs = ReadOperation::SubmoduleRefs { submodule_path: submodule_path.clone() };
            let operation = ReadOperation::SubmoduleHistory { submodule_path, head, limit };
            let (refs, page) =
                tokio::join!(session.load(path.clone(), refs), session.load(path, operation));
            let page = page?.into_log_page()?;
            let refs = Listing::from_read(refs.and_then(ReadResult::into_submodule_refs));
            Ok(SubmodulePage { nodes: page.nodes, more: page.has_more, refs })
        })
    }

    pub fn stash_patch(&self, path: PathBuf, stash: &StashEntry) -> RuntimeFuture<String> {
        let operation = ReadOperation::StashShowPatch {
            old_sha: Some(stash.parent_oid.clone()),
            new_sha: stash.oid.clone(),
            untracked_sha: stash.untracked_parent_oid.clone(),
        };
        self.on_session(move |session| async move {
            session.load(path, operation).await?.into_stash_show_patch()
        })
    }

    pub fn export_text(&self, destination: PathBuf, contents: String) -> RuntimeFuture<()> {
        self.blocking(EXPORT_OPERATION, move || {
            std::fs::write(&destination, contents).map_err(|error| Error::Repo {
                operation: EXPORT_OPERATION,
                path: Some(destination.clone()),
                detail: error.to_string(),
            })
        })
    }
}

async fn table_text(
    session: &Arc<DashboardSession>,
    path: &Path,
    source: Option<&shared_types::DiffBlob>,
) -> Result<Option<String>> {
    let Some(source) = source.cloned() else {
        return Ok(None);
    };
    let read = ReadOperation::TableText { source };
    let text = session.load(path.to_path_buf(), read).await?.into_table_text()?;
    let refused = Error::Validation { reason: copy::TABLE_REFUSED.to_owned() };
    text.map(Some).ok_or(refused)
}
