use super::*;
use crate::model::TextTarget;
use gitvane_core::new_pull_request::{
    PullRequestOffer, PullRequestRequests, PullRequestSubmission, offer_pull_request,
    request_on_provider, submit_pull_request,
};
use gitvane_core::provider_adapter::NewPullRequest;
use gitvane_core::pull_request_text::{
    PullRequestText, TextWrite, read_pull_request_text, write_pull_request_text,
};
use shared_types::provider::ProviderRepository;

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

    pub fn offer_pull_request(
        &self,
        path: PathBuf,
        head_branch: String,
        base_branch: Option<String>,
    ) -> RuntimeFuture<Option<PullRequestOffer>> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let metadata = git_engine::repository_metadata(repository_text(&path)?)?;
            offer_pull_request(
                environment.store(),
                environment.provider(),
                (path, metadata.common().to_path_buf()),
                head_branch,
                base_branch,
            )
            .await
        })
    }

    pub fn submit_pull_request(
        &self,
        repository: ProviderRepository,
        new: NewPullRequest,
    ) -> RuntimeFuture<PullRequestSubmission> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            submit_pull_request(environment.provider(), repository, &new).await
        })
    }

    pub fn request_for_pull_request(
        &self,
        repository: ProviderRepository,
        number: u64,
        requests: PullRequestRequests,
    ) -> RuntimeFuture<()> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            request_on_provider(environment.provider(), repository, number, &requests).await
        })
    }

    pub fn read_pull_request_text(&self, target: TextTarget) -> RuntimeFuture<PullRequestText> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            read_pull_request_text(environment.provider(), &target.repository, target.number).await
        })
    }

    pub fn write_pull_request_text(
        &self,
        target: TextTarget,
        seen: PullRequestText,
        new: PullRequestText,
    ) -> RuntimeFuture<TextWrite> {
        self.on_providers(move |providers| async move {
            let environment = providers?.environment;
            let TextTarget { repository, number } = target;
            write_pull_request_text(environment.provider(), repository, number, &seen, new).await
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
