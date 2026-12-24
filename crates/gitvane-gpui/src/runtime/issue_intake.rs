use super::*;

impl RepositoryRuntime {
    pub fn with_issues(mut self, store: Arc<store::SqlStore>) -> Self {
        self.issues = Some(Arc::new(IssueIntake::new(store)));
        self
    }

    pub fn issue_intake(&self) -> Result<Arc<IssueIntake>> {
        self.issues
            .clone()
            .ok_or_else(|| Error::Validation { reason: ISSUE_INTAKE_UNAVAILABLE.to_owned() })
    }

    pub(super) fn on_issue_intake<T, Fut>(
        &self,
        body: impl FnOnce(Result<Arc<IssueIntake>>) -> Fut,
    ) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        run_on(&self.handle, body(self.issue_intake()))
    }

    pub(super) fn blocking<T: Send + 'static>(
        &self,
        label: &'static str,
        work: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> RuntimeFuture<T> {
        run_on(&self.handle, run_blocking(label, work))
    }

    pub fn issue_marks(&self, path: PathBuf) -> RuntimeFuture<IssueMarks> {
        let providers = self.providers.clone().filter(|_| !is_remote_path(&path));
        self.on_issue_intake(move |issues| async move {
            let environment = providers.as_ref().map(|provider| provider.environment.as_ref());
            issues?.issue_marks(path_text(&path)?, environment).await
        })
    }

    pub fn mark_issue(
        &self,
        path: PathBuf,
        connection_id: String,
        key: String,
        observed_update: Option<i64>,
    ) -> RuntimeFuture<()> {
        let providers = self.providers.clone().filter(|_| !is_remote_path(&path));
        self.on_issue_intake(move |issues| async move {
            let environment = providers.as_ref().map(|provider| provider.environment.as_ref());
            issues?
                .mark_issue(path_text(&path)?, environment, connection_id, key, observed_update)
                .await
        })
    }

    pub fn cached_issue_listing(
        &self,
        path: PathBuf,
        scope: IssueScope,
        cursor: IssueCursor,
    ) -> RuntimeFuture<Option<IssueListing>> {
        let issues = self.issue_intake();
        self.on_session(move |session| async move {
            let issues = issues?;
            let configured = tracker_bindings(&session, &issues, &path).await?;
            issues.cached_list(path_text(&path)?, scope, &cursor, configured).await
        })
    }

    pub fn issue_listing(
        &self,
        path: PathBuf,
        scope: IssueScope,
        cursor: IssueCursor,
    ) -> RuntimeFuture<IssueListing> {
        self.issue_window(path, scope, cursor, IssueCursor::new())
    }

    pub fn issue_window(
        &self,
        path: PathBuf,
        scope: IssueScope,
        cursor: IssueCursor,
        depth: IssueCursor,
    ) -> RuntimeFuture<IssueListing> {
        let issues = self.issue_intake();
        self.on_session(move |session| async move {
            let issues = issues?;
            let repository = path_text(&path)?;
            let configured = tracker_bindings(&session, &issues, &path).await?;
            issues.list_window(repository, scope, &cursor, configured, &depth).await
        })
    }

    pub fn open_issue(
        &self,
        path: PathBuf,
        connection_id: String,
        issue_id: String,
    ) -> RuntimeFuture<()> {
        let issues = self.issue_intake();
        self.on_session(move |session| {
            open_tracked_issue(session, issues, path, issue_id, connection_id)
        })
    }

    pub fn issue_preview(
        &self,
        path: PathBuf,
        issue_id: String,
        connection_id: String,
    ) -> RuntimeFuture<TrackerIssueOutcome> {
        let issues = self.issue_intake();
        self.on_session(move |session| async move {
            let issues = issues?;
            let repository = repository_text(&path)?;
            let configured = tracker_bindings(&session, &issues, &path).await?;
            issues.preview(repository, &connection_id, &issue_id, configured).await
        })
    }

    pub fn issue_sources(
        &self,
        path: PathBuf,
        issue_id: String,
    ) -> RuntimeFuture<Vec<TrackerIssueOutcome>> {
        let issues = self.issue_intake();
        self.on_session(move |session| async move {
            let issues = issues?;
            let repository = repository_text(&path)?;
            let configured = tracker_bindings(&session, &issues, &path).await?;
            issues.preview_sources(repository, &issue_id, configured).await
        })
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

    pub fn start_pull_request_url(
        &self,
        path: PathBuf,
        remote_ref_name: String,
        expected_oid: String,
    ) -> RuntimeFuture<String> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let repo_path = repository_text(&path)?.to_owned();
            let metadata = git_engine::repository_metadata(&repo_path)?;
            start_pull_request_url_for_local(
                environment.store(),
                environment.provider(),
                metadata.common(),
                shared_types::ResolveRemoteBranchReviewRequest {
                    repo_path,
                    remote_ref_name,
                    expected_oid,
                },
            )
            .await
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

    pub fn jira_action(
        &self,
        path: PathBuf,
        connection_id: String,
        issue_id: String,
        action: JiraIssueAction,
    ) -> RuntimeFuture<Vec<IssueTransition>> {
        let issues = self.issue_intake();
        self.on_session(move |session| async move {
            let issues = issues?;
            let repository = path_text(&path)?;
            let configured = tracker_bindings(&session, &issues, &path).await?;
            issues.jira(repository, &connection_id, &issue_id, action, configured).await
        })
    }

    pub fn link_issues(
        &self,
        path: PathBuf,
        connection_id: String,
        prefix: String,
    ) -> RuntimeFuture<()> {
        let issues = self.issue_intake();
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let issues = issues?;
            let repository = path_text(&path)?.to_owned();
            session
                .with_repository_lease(path, || async move {
                    issues.link(&repository, &connection_id, &prefix).await
                })
                .await
        })
    }
}
