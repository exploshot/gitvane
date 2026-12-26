use super::*;

const MALFORMED_GRAPHQL_ENVELOPE: &str = "the provider GraphQL response envelope is malformed";
const GRAPHQL_ERRORS: &str = "the provider returned GraphQL errors for the query";
const GRAPHQL_ERROR_DIAGNOSTICS_LIMIT: usize = 3;
const GRAPHQL_ERROR_PATH_SEGMENTS_LIMIT: usize = 5;
const GRAPHQL_ERROR_UNKNOWN: &str = "unknown";
const GRAPHQL_SEGMENT: &str = "graphql";
pub(super) const GRAPHQL_ERROR_FORBIDDEN: &str = "forbidden";
pub(super) const GRAPHQL_ERROR_NOT_FOUND: &str = "not_found";
const REFUSED_REPOSITORY: &str = "repository";
const GRAPHQL_RATE_LIMIT_FIELD: &str = "rateLimit";
const GRAPHQL_RESET_AT_FIELD: &str = "resetAt";
const GRAPHQL_RESET_AT_MALFORMED: &str = "; resetAt malformed";
const GRAPHQL_ERROR_INVALID: &str = "invalid";
const GRAPHQL_ERROR_INSUFFICIENT_SCOPES: &str = "insufficient_scopes";
const GRAPHQL_ERROR_RESOURCE_ACCESS: &str = "resource_access";
const GRAPHQL_ERROR_COMPLEXITY: &str = "complexity";
const GRAPHQL_ERROR_INTERNAL: &str = "internal";
const GRAPHQL_ERROR_BAD_CREDENTIALS_MESSAGE: &str = "bad credentials";
const GRAPHQL_ERROR_REQUIRED_SCOPES_MESSAGE: &str = "required scopes";
const GRAPHQL_ERROR_REQUIRES_AUTHENTICATION_MESSAGE: &str = "requires authentication";
const GRAPHQL_ERROR_MUST_BE_AUTHENTICATED_MESSAGE: &str = "must be authenticated";
const GRAPHQL_ERROR_NOT_AUTHORIZED_MESSAGE: &str = "not authorized";
const GRAPHQL_ERROR_RESOURCE_ACCESS_MESSAGE: &str = "resource not accessible";
const GRAPHQL_ERROR_VALIDATION_MESSAGE: &str = "validation";
const GRAPHQL_ERROR_UNDEFINED_FIELD_MESSAGE: &str = "cannot query field";
const GRAPHQL_ERROR_COMPLEXITY_MESSAGE: &str = "complexity";
const GRAPHQL_ERROR_NODE_LIMIT_MESSAGE: &str = "node limit";
const GRAPHQL_ERROR_RESOURCE_LIMIT_MESSAGE: &str = "resource limit";
const GRAPHQL_ERROR_RATE_LIMIT_MESSAGE: &str = "rate limit";
const GRAPHQL_ERROR_INTERNAL_MESSAGE: &str = "internal server error";
const GRAPHQL_ERROR_EXECUTION_MESSAGE: &str = "something went wrong while executing";
const GRAPHQL_INBOX_OPERATION: &str = "PullRequestInboxPage";
const GRAPHQL_SYNC_OPERATION: &str = "PullRequestSyncPage";
const THREAD_ID_FIELD: &str = "review thread id";
const REVIEW_THREADS_PAGE_SIZE: usize = 50;
const REVIEW_THREAD_COMMENTS_PAGE_SIZE: usize = 100;
const INVALID_GITLAB_QUERY: &str = "GitLab query is invalid";
const GITLAB_REVIEWER_SIZE_FIELD: &str = "reviewerSize";
const GITLAB_REVIEWERS_OPERATION: &str = "GitLabMergeRequestReviewerStates";
const GITLAB_BASE_REFS_OPERATION: &str = "GitLabMergeRequestBaseRefs";
const GITLAB_PIPELINE_GRAPH_OPERATION: &str = "GitLabPipelineGraph";
const GITLAB_PIPELINE_ID_PREFIX: &str = "gid://gitlab/Ci::Pipeline/";
const GITLAB_GRAPH_PAGE_SIZE: usize = 100;
const MAX_GITLAB_GRAPH_PAGES: usize = 5;
const GRAPHQL_INBOX_SEARCH_PATH: &str = "search";
const GRAPHQL_INBOX_AUTHOR_PATH: &str = "search.nodes.author";
const GRAPHQL_INBOX_REPOSITORY_PATH: &str = "search.nodes.repository";
const GRAPHQL_INBOX_LABELS_PATH: &str = "search.nodes.labels";
const GRAPHQL_INBOX_REVIEW_REQUESTS_PATH: &str = "search.nodes.reviewRequests";
const GRAPHQL_INBOX_LATEST_REVIEWS_PATH: &str = "search.nodes.latestReviews";
const GRAPHQL_SYNC_REPOSITORY_PATH: &str = "repository";
const GRAPHQL_SYNC_AUTHOR_PATH: &str = "repository.pullRequests.nodes.author";
const GRAPHQL_SYNC_LABELS_PATH: &str = "repository.pullRequests.nodes.labels";
const GRAPHQL_SYNC_REVIEW_REQUESTS_PATH: &str = "repository.pullRequests.nodes.reviewRequests";
const GRAPHQL_SYNC_LATEST_REVIEWS_PATH: &str = "repository.pullRequests.nodes.latestReviews";
const AUTHORED_INBOX_QUALIFIER: &str = "author:@me";
const REVIEW_REQUESTED_INBOX_QUALIFIER: &str = "review-requested:@me";
const OPEN_INBOX_STATE_QUALIFIER: &str = "is:open";
const RECENT_INBOX_STATE_QUALIFIER: &str = "is:closed";
const OPEN_INBOX_SORT: &str = "created-desc";
const RECENT_INBOX_SORT: &str = "updated-desc";
const INVALID_OWNER: &str = "invalid repository owner";
const INVALID_NAME: &str = "invalid repository name";
const INVALID_SYNC_CURSOR: &str = "invalid sync cursor";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubSyncRequest {
    owner: String,
    name: String,
    cursor: Option<String>,
    pass: PullRequestSyncPass,
    page_size: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubPullRequestRefRequest {
    repository: GitHubSyncRequest,
    number: u32,
}

impl GitHubPullRequestRefRequest {
    pub(crate) fn new(owner: &str, name: &str, number: u64) -> Result<Self> {
        Ok(Self {
            repository: GitHubSyncRequest::new(owner, name, None, PullRequestSyncPass::Full)?,
            number: crate::contract::sync::checked_pr_number(number)?,
        })
    }

    pub(crate) fn new_with_cursor(
        owner: &str,
        name: &str,
        number: u64,
        cursor: Option<&str>,
    ) -> Result<Self> {
        Ok(Self {
            repository: GitHubSyncRequest::new(owner, name, cursor, PullRequestSyncPass::Full)?,
            number: crate::contract::sync::checked_pr_number(number)?,
        })
    }

    pub(crate) fn hover_review_variables(&self) -> pull_request_hover_review::Variables {
        pull_request_hover_review::Variables {
            owner: self.repository.owner().to_owned(),
            name: self.repository.name().to_owned(),
            number: i64::from(self.number),
        }
    }

    pub(crate) fn timeline_variables(
        &self,
        limit: usize,
    ) -> Result<pull_request_timeline::Variables> {
        Ok(pull_request_timeline::Variables {
            owner: self.repository.owner().to_owned(),
            name: self.repository.name().to_owned(),
            number: i64::from(self.number),
            limit: to_graphql_int(limit)?,
        })
    }

    pub(crate) fn conversation_probe_variables(
        &self,
    ) -> pull_request_conversation_probe::Variables {
        pull_request_conversation_probe::Variables {
            owner: self.repository.owner().to_owned(),
            name: self.repository.name().to_owned(),
            number: i64::from(self.number),
        }
    }

    pub(crate) fn review_threads_variables(
        &self,
    ) -> Result<pull_request_review_threads::Variables> {
        Ok(pull_request_review_threads::Variables {
            owner: self.repository.owner().to_owned(),
            name: self.repository.name().to_owned(),
            number: i64::from(self.number),
            cursor: self.repository.cursor().map(str::to_owned),
            thread_size: to_graphql_int(REVIEW_THREADS_PAGE_SIZE)?,
            comment_size: to_graphql_int(REVIEW_THREAD_COMMENTS_PAGE_SIZE)?,
        })
    }
}

pub type GitHubHoverReviewRequest = GitHubPullRequestRefRequest;
pub type GitHubPullRequestTimelineRequest = GitHubPullRequestRefRequest;
pub type GitHubConversationProbeRequest = GitHubPullRequestRefRequest;
pub type GitHubReviewThreadsRequest = GitHubPullRequestRefRequest;

fn checked_cursor(cursor: &str) -> Result<String> {
    if cursor.is_empty()
        || cursor.len() > crate::contract::sync::MAX_SYNC_CURSOR_BYTES
        || !cursor.is_ascii()
        || cursor.chars().any(char::is_control)
    {
        return Err(invalid(INVALID_SYNC_CURSOR));
    }
    Ok(cursor.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubThreadCommentsRequest {
    thread_id: String,
    cursor: String,
}

impl GitHubThreadCommentsRequest {
    pub(crate) fn new(thread_id: &str, cursor: &str) -> Result<Self> {
        Ok(Self {
            thread_id: crate::github_mutations::node_id(thread_id, THREAD_ID_FIELD)?,
            cursor: checked_cursor(cursor)?,
        })
    }

    pub(crate) fn variables(&self) -> Result<review_thread_comments::Variables> {
        Ok(review_thread_comments::Variables {
            thread_id: self.thread_id.clone(),
            cursor: Some(self.cursor.clone()),
            comment_size: to_graphql_int(REVIEW_THREAD_COMMENTS_PAGE_SIZE)?,
        })
    }
}

impl GitHubSyncRequest {
    pub(crate) fn new(
        owner: &str,
        name: &str,
        cursor: Option<&str>,
        pass: PullRequestSyncPass,
    ) -> Result<Self> {
        let max_segment = crate::contract::identity::MAX_LOCATOR_SEGMENT_BYTES;
        if owner.is_empty() || owner.len() > max_segment || owner.chars().any(char::is_control) {
            return Err(invalid(INVALID_OWNER));
        }
        if name.is_empty() || name.len() > max_segment || name.chars().any(char::is_control) {
            return Err(invalid(INVALID_NAME));
        }
        let cursor = cursor.map(checked_cursor).transpose()?;
        Ok(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
            cursor,
            pass,
            page_size: pass.page_size(),
        })
    }

    pub(crate) fn page_size(&self) -> usize {
        self.page_size
    }

    pub(crate) fn capped_to(&self, cap: usize) -> Self {
        Self { page_size: self.page_size.min(cap), ..self.clone() }
    }

    pub(crate) fn halved(&self) -> Self {
        let halved = (self.page_size / SYNC_PAGE_SIZE_DIVISOR).max(SYNC_PAGE_SIZE_FLOOR);
        Self { page_size: halved, ..self.clone() }
    }

    pub(crate) fn states(&self) -> Vec<pull_request_sync_page::PullRequestState> {
        use PullRequestSyncPass::{Full, History, Open};
        use pull_request_sync_page::PullRequestState::{CLOSED, MERGED, OPEN};
        match self.pass {
            Open => vec![OPEN],
            History => vec![MERGED, CLOSED],
            Full => vec![OPEN, MERGED, CLOSED],
        }
    }

    pub(crate) fn probe_variables(&self) -> Result<pull_request_sync_probe::Variables> {
        Ok(pull_request_sync_probe::Variables {
            owner: self.owner.clone(),
            name: self.name.clone(),
            cursor: self.cursor.clone(),
            states: self.states(),
            page_size: to_graphql_int(self.page_size)?,
        })
    }

    pub(crate) fn owner(&self) -> &str {
        &self.owner
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubInboxRequest {
    bucket: PrInboxBucket,
    state: PrInboxStateScope,
    recent_since: String,
    cursor: Option<String>,
}

impl GitHubInboxRequest {
    pub fn new(
        bucket: PrInboxBucket,
        state: PrInboxStateScope,
        recent_since: String,
        cursor: Option<&str>,
    ) -> Result<Self> {
        let cursor = match cursor {
            Some(raw) => Some(checked_inbox_cursor(raw)?.to_owned()),
            None => None,
        };
        Ok(Self { bucket, state, recent_since, cursor })
    }

    pub fn bucket(&self) -> PrInboxBucket {
        self.bucket
    }

    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    pub(crate) fn probe_variables(&self) -> Result<pull_request_inbox_probe::Variables> {
        Ok(pull_request_inbox_probe::Variables {
            search: self.search(),
            cursor: self.cursor.clone(),
            page_size: to_graphql_int(INBOX_GRAPHQL_PAGE_SIZE)?,
        })
    }

    pub fn search(&self) -> String {
        let role = match self.bucket {
            PrInboxBucket::Authored => AUTHORED_INBOX_QUALIFIER,
            PrInboxBucket::ReviewRequested => REVIEW_REQUESTED_INBOX_QUALIFIER,
        };
        match self.state {
            PrInboxStateScope::Open => {
                format!(
                    "is:pr {OPEN_INBOX_STATE_QUALIFIER} archived:false {role} sort:{OPEN_INBOX_SORT}"
                )
            }
            PrInboxStateScope::Recent => format!(
                "is:pr {RECENT_INBOX_STATE_QUALIFIER} archived:false {role} updated:>={} sort:{RECENT_INBOX_SORT}",
                self.recent_since
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitHubGraphQlRequest {
    Sync(GitHubSyncRequest),
    Inbox(GitHubInboxRequest),
}

impl GitHubGraphQlRequest {
    fn operation(&self) -> &'static str {
        match self {
            Self::Sync(_) => GRAPHQL_SYNC_OPERATION,
            Self::Inbox(_) => GRAPHQL_INBOX_OPERATION,
        }
    }

    fn payload(&self) -> Result<Value> {
        let page_size = to_graphql_int(match self {
            Self::Sync(request) => request.page_size(),
            Self::Inbox(_) => crate::contract::sync::MAX_PULL_REQUESTS_PER_PAGE,
        })?;
        let label_size = to_graphql_int(crate::contract::sync::MAX_SYNC_LABELS)?;
        let reviewer_size = to_graphql_int(crate::contract::sync::MAX_SYNC_REVIEWERS)?;
        let encoded = match self {
            Self::Sync(request) => serde_json::to_value(PullRequestSyncPage::build_query(
                pull_request_sync_page::Variables {
                    owner: request.owner().to_owned(),
                    name: request.name().to_owned(),
                    cursor: request.cursor().map(str::to_owned),
                    states: request.states(),
                    page_size,
                    label_size,
                    reviewer_size,
                },
            )),
            Self::Inbox(request) => serde_json::to_value(PullRequestInboxPage::build_query(
                pull_request_inbox_page::Variables {
                    search: request.search(),
                    cursor: request.cursor().map(str::to_owned),
                    page_size: to_graphql_int(INBOX_GRAPHQL_PAGE_SIZE)?,
                    label_size,
                    reviewer_size,
                },
            )),
        };
        encoded.map_err(|_| invalid(REQUEST_NOT_ENCODABLE))
    }
}

fn to_graphql_int(value: usize) -> Result<i64> {
    i64::try_from(value).map_err(|_| invalid(REQUEST_NOT_ENCODABLE))
}

const GITHUB_GRAPHQL_REQUESTS_PER_POINT: usize = 100;
const INBOX_SEARCH_REQUESTS: usize = 1;
const INBOX_NESTED_CONNECTIONS: usize = 4;
const INBOX_GRAPHQL_PAGE_SIZE: usize =
    (GITHUB_GRAPHQL_REQUESTS_PER_POINT - INBOX_SEARCH_REQUESTS) / INBOX_NESTED_CONNECTIONS;

const GITLAB_REVIEWERS_QUERY: &str = r#"query GitLabMergeRequestReviewerStates($projectPath: ID!, $iids: [String!]!, $pageSize: Int!, $reviewerSize: Int!) {
  project(fullPath: $projectPath) {
    fullPath
    mergeRequests(iids: $iids, first: $pageSize) {
      nodes {
        iid
        reviewers(first: $reviewerSize) {
          nodes {
            username
            mergeRequestInteraction { reviewState }
          }
          pageInfo { hasNextPage }
        }
      }
      pageInfo { hasNextPage }
    }
  }
}
"#;

const GITLAB_BASE_REFS_QUERY: &str = r#"query GitLabMergeRequestBaseRefs($projectPath: ID!, $iids: [String!]!, $pageSize: Int!) {
  project(fullPath: $projectPath) {
    fullPath
    mergeRequests(iids: $iids, first: $pageSize) {
      nodes {
        iid
        diffRefs { baseSha }
      }
      pageInfo { hasNextPage }
    }
  }
}
"#;

const GITLAB_PIPELINE_GRAPH_QUERY: &str = r#"query GitLabPipelineGraph($projectPath: ID!, $pipelineId: CiPipelineID!, $pageSize: Int!, $after: String) {
  project(fullPath: $projectPath) {
    pipeline(id: $pipelineId) {
      stages { nodes { name } }
      jobs(first: $pageSize, after: $after, retried: false) {
        nodes {
          name
          needs { nodes { name } }
        }
        pageInfo { hasNextPage endCursor }
      }
    }
  }
}
"#;

#[derive(Debug, Default)]
pub(crate) struct GitlabPipelineGraph {
    pub stages: Vec<String>,
    pub needs: BTreeMap<String, Vec<String>>,
}

fn node_names(connection: &Value) -> Result<Vec<String>> {
    wire::list(connection, "nodes")?.iter().map(|node| wire::ci_name(node, "name")).collect()
}

impl ApiClient {
    pub(crate) async fn execute_gitlab_pipeline_graph(
        &self,
        project_path: &str,
        pipeline_id: &str,
    ) -> Result<GitlabPipelineGraph> {
        let url = self.credential.origin().gitlab_graphql_url()?;
        let mut graph = GitlabPipelineGraph::default();
        let mut after = None;
        for _ in 0..MAX_GITLAB_GRAPH_PAGES {
            let variables = serde_json::json!({
                "projectPath": project_path,
                "pipelineId": format!("{GITLAB_PIPELINE_ID_PREFIX}{pipeline_id}"),
                "pageSize": GITLAB_GRAPH_PAGE_SIZE,
                "after": after,
            });
            let payload = serde_json::json!({
                "query": GITLAB_PIPELINE_GRAPH_QUERY,
                "variables": variables,
            });
            let response = self
                .execute_graphql(
                    url.clone(),
                    payload,
                    GITLAB_PIPELINE_GRAPH_OPERATION,
                    BackoffPolicy::bounded(),
                )
                .await?;
            let project = wire::object(wire::object(&response.value, "data")?, "project")?;
            let pipeline = wire::object(project, "pipeline")?;
            graph.stages = node_names(wire::object(pipeline, "stages")?)?;
            let jobs = wire::object(pipeline, "jobs")?;
            for job in wire::list(jobs, "nodes")? {
                let needs = node_names(wire::object(job, "needs")?)?;
                graph.needs.insert(wire::ci_name(job, "name")?, needs);
            }
            let page = wire::object(jobs, "pageInfo")?;
            if !wire::flag(page, "hasNextPage")? {
                return Ok(graph);
            }
            after = Some(wire::text(page, "endCursor")?);
        }
        Err(wire::rejected("pipeline.jobs.pageInfo"))
    }

    pub(crate) async fn execute_github_sync(
        &self,
        request: &GitHubSyncRequest,
        budget: &SyncPageBudget,
    ) -> Result<GraphQlResponse> {
        let mut attempt = request.capped_to(budget.cap());
        loop {
            let degradable = attempt.page_size() > SYNC_PAGE_SIZE_FLOOR;
            let policy =
                if degradable { BackoffPolicy::degrading() } else { BackoffPolicy::minimum_page() };
            let url = self.credential.origin().resolve(&[GRAPHQL_SEGMENT], &[])?;
            let graphql = GitHubGraphQlRequest::Sync(attempt.clone());
            match self
                .execute_graphql_classified(url, graphql.payload()?, graphql.operation(), policy)
                .await
            {
                Ok(response) => return Ok(response),
                Err(failure) if degradable && failure.halves_page() => {
                    self.sleeper.sleep(BASE_BACKOFF).await;
                    attempt = attempt.halved();
                    budget.lower_to(attempt.page_size());
                }
                Err(failure) => return Err(failure.error),
            }
        }
    }

    pub async fn execute_github_graphql(
        &self,
        request: &GitHubGraphQlRequest,
    ) -> Result<GraphQlResponse> {
        let url = self.github_graphql_url()?;
        self.execute_graphql(url, request.payload()?, request.operation(), BackoffPolicy::bounded())
            .await
    }

    pub(crate) fn github_graphql_url(&self) -> Result<Url> {
        let origin = self.credential.origin();
        match self.scope().instance().deployment() {
            Deployment::SelfHosted => origin.ghes_graphql_url(),
            Deployment::Cloud => origin.resolve(&[GRAPHQL_SEGMENT], &[]),
        }
    }

    pub(crate) async fn execute_github_query<Q: ReadQuery>(
        &self,
        variables: Q::Variables,
    ) -> Result<Q::ResponseData> {
        self.execute_github_response::<Q>(variables).await?.into_data().map(|(data, _)| data)
    }

    pub(crate) async fn execute_github_response<Q: ReadQuery>(
        &self,
        variables: Q::Variables,
    ) -> Result<GraphQlResponse> {
        let (url, payload, operation) = self.github_request::<Q>(variables)?;
        self.execute_graphql(url, payload, operation, BackoffPolicy::bounded()).await
    }

    pub(crate) async fn execute_github_listing<Q: ReadQuery>(
        &self,
        variables: Q::Variables,
    ) -> Result<GraphQlResponse> {
        let (url, payload, operation) = self.github_request::<Q>(variables)?;
        self.execute_graphql_classified(url, payload, operation, BackoffPolicy::bounded())
            .await
            .map_err(|failure| match failure.refusal {
                Some((status, refusal)) => Error::ProviderResponse {
                    provider: self.scope().instance().kind().label().to_string(),
                    status_code: status.as_u16(),
                    detail: refusal
                        .detail_for(self.call(Some(operation)).source, Some(REFUSED_REPOSITORY)),
                },
                None => failure.error,
            })
    }

    fn github_request<Q: ReadQuery>(
        &self,
        variables: Q::Variables,
    ) -> Result<(Url, Value, &'static str)> {
        let url = self.github_graphql_url()?;
        let body = Q::build_query(variables);
        let payload = serde_json::to_value(&body).map_err(|_| invalid(REQUEST_NOT_ENCODABLE))?;
        Ok((url, payload, body.operation_name))
    }

    pub(crate) async fn execute_gitlab_base_refs(
        &self,
        project_path: &str,
        iids: &[u32],
    ) -> Result<GraphQlResponse> {
        self.execute_gitlab_pull_request_query(
            project_path,
            iids,
            (GITLAB_BASE_REFS_QUERY, GITLAB_BASE_REFS_OPERATION),
            None,
        )
        .await
    }

    pub(crate) async fn execute_gitlab_reviewer_states(
        &self,
        project_path: &str,
        iids: &[u32],
    ) -> Result<GraphQlResponse> {
        self.execute_gitlab_pull_request_query(
            project_path,
            iids,
            (GITLAB_REVIEWERS_QUERY, GITLAB_REVIEWERS_OPERATION),
            Some(crate::contract::sync::MAX_SYNC_REVIEWERS),
        )
        .await
    }

    async fn execute_gitlab_pull_request_query(
        &self,
        project_path: &str,
        iids: &[u32],
        (query, operation): (&str, &'static str),
        reviewer_size: Option<usize>,
    ) -> Result<GraphQlResponse> {
        if self.scope().instance().kind() != ProviderKind::GitLab
            || iids.is_empty()
            || iids.len() > crate::contract::sync::MAX_PULL_REQUESTS_PER_PAGE
        {
            return Err(invalid(&format!("{operation}: {INVALID_GITLAB_QUERY}")));
        }
        let url = self.credential.origin().gitlab_graphql_url()?;
        let iids: Vec<String> = iids.iter().map(u32::to_string).collect();
        let mut variables = serde_json::json!({
            "projectPath": project_path,
            "iids": iids,
            "pageSize": crate::contract::sync::MAX_PULL_REQUESTS_PER_PAGE,
        });
        if let Some(size) = reviewer_size {
            variables[GITLAB_REVIEWER_SIZE_FIELD] = size.into();
        }
        let payload = serde_json::json!({ "query": query, "variables": variables });
        self.execute_graphql(url, payload, operation, BackoffPolicy::bounded()).await
    }

    async fn execute_graphql(
        &self,
        url: Url,
        payload: Value,
        operation: &'static str,
        policy: BackoffPolicy,
    ) -> Result<GraphQlResponse> {
        self.execute_graphql_classified(url, payload, operation, policy)
            .await
            .map_err(|failure| failure.error)
    }

    async fn execute_graphql_classified(
        &self,
        url: Url,
        payload: Value,
        operation: &'static str,
        policy: BackoffPolicy,
    ) -> std::result::Result<GraphQlResponse, GraphQlFailure> {
        let bytes = encode_request(&payload)?;
        let checked_url = url.clone();
        let attempted = self
            .attempt_classified(
                Method::POST,
                AttemptPlan::new(Method::GET, policy, Some(operation)),
                url,
                Some(bytes),
                &HeaderMap::new(),
                BodyExpectation::Json,
            )
            .await?;
        match attempted.post_commit_fault {
            Some(fault) => {
                Err(read_post_commit_fault(self.scope().instance().kind().label(), &fault).into())
            }
            None => {
                let call = self.call(Some(operation));
                self.check_status_as(&checked_url, &attempted.response, call)?;
                let rate_limit = RateLimit::from_headers(&attempted.response.headers)?;
                let context = self.decode_context(&checked_url, operation)?;
                let value =
                    decode_body(&attempted.response, &context).map_err(|error| GraphQlFailure {
                        error,
                        exhausted_on: Some(ConnectionFailure::MalformedResponse),
                        refusal: None,
                    })?;
                if value.get("errors").is_some()
                    && let Some(demand) = self.sign_on_demand(&attempted.response.headers)
                {
                    return Err(demand.into());
                }
                if let Some(blocked) = self.graphql_app_block(&value) {
                    return Err(blocked.into());
                }
                validate_graphql_envelope(
                    &value,
                    operation,
                    call,
                    self.scope().instance().kind(),
                    &self.clock.now()?,
                    || self.response_reset_at(&attempted.response.headers),
                )
                .map_err(|error| GraphQlFailure {
                    exhausted_on: envelope_exhaustion(&value),
                    refusal: envelope_refusal(&value),
                    error,
                })?;
                Ok(GraphQlResponse { value, rate_limit, headers: attempted.response.headers })
            }
        }
    }
}

pub(super) fn validate_graphql_envelope(
    value: &Value,
    operation: &'static str,
    call: SpendCall,
    provider: ProviderKind,
    now: &Timestamp,
    header_reset: impl FnOnce() -> Result<Option<i64>>,
) -> Result<()> {
    if !value.is_object() {
        return Err(invalid(MALFORMED_GRAPHQL_ENVELOPE));
    }
    if let Some(errors) = value.get("errors") {
        let errors_array = errors.as_array().ok_or_else(|| invalid(MALFORMED_GRAPHQL_ENVELOPE))?;
        if !errors_array.is_empty() {
            if errors_array
                .iter()
                .any(|error| graphql_error_category(error) == GRAPHQL_ERROR_RATE_LIMITED)
            {
                let mut detail = graphql_error_detail(operation, errors_array);
                let reset_at = match graphql_reset_at(value, now)? {
                    GraphQlReset::Bounded(reset) => Some(reset),
                    GraphQlReset::Absent => header_reset()?,
                    GraphQlReset::Malformed => {
                        detail.push_str(GRAPHQL_RESET_AT_MALFORMED);
                        header_reset()?
                    }
                };
                return Err(rate_limited_refusal(
                    provider.label(),
                    RateLimitKind::Primary,
                    operation,
                    Some(call),
                    detail,
                    reset_at,
                ));
            }
            return Err(Error::Provider {
                provider: provider.label().to_string(),
                detail: graphql_error_detail(operation, errors_array),
            });
        }
    }
    let data = value.get("data").ok_or_else(|| invalid(MALFORMED_GRAPHQL_ENVELOPE))?;
    if !data.is_object() {
        return Err(invalid(MALFORMED_GRAPHQL_ENVELOPE));
    }
    Ok(())
}

enum GraphQlReset {
    Absent,
    Malformed,
    Bounded(i64),
}

#[derive(Deserialize)]
struct CostEnvelope {
    data: Option<CostData>,
}

#[derive(Deserialize)]
struct CostData {
    #[serde(rename = "rateLimit")]
    rate_limit: Option<CostRateLimit>,
}

#[derive(Deserialize)]
struct CostRateLimit {
    cost: Option<Value>,
}

pub(super) fn graphql_cost(call: SpendCall, body: &[u8]) -> HeaderReading {
    if call.graphql_operation.is_none() {
        return HeaderReading::Absent;
    }
    let envelope = match serde_json::from_slice::<CostEnvelope>(body) {
        Ok(envelope) => envelope,
        Err(error) if error.is_data() => return HeaderReading::Malformed,
        Err(_) => return HeaderReading::Absent,
    };
    let cost =
        envelope.data.and_then(|data| data.rate_limit).and_then(|rate_limit| rate_limit.cost);
    match cost {
        None | Some(Value::Null) => HeaderReading::Absent,
        Some(cost) => match cost.as_u64() {
            Some(points) => HeaderReading::Value(points),
            None => HeaderReading::Malformed,
        },
    }
}

fn graphql_reset_at(value: &Value, now: &Timestamp) -> Result<GraphQlReset> {
    let Some(rate_limit) = value.get("data").and_then(|data| data.get(GRAPHQL_RATE_LIMIT_FIELD))
    else {
        return Ok(GraphQlReset::Absent);
    };
    match rate_limit.get(GRAPHQL_RESET_AT_FIELD) {
        None | Some(Value::Null) => Ok(GraphQlReset::Absent),
        Some(Value::String(raw)) => match Timestamp::parse(raw, GRAPHQL_RESET_AT_FIELD) {
            Ok(reset) => bounded_reset(reset.seconds_since_epoch(), now).map(GraphQlReset::Bounded),
            Err(Error::Validation { .. }) => Ok(GraphQlReset::Malformed),
            Err(error) => Err(error),
        },
        Some(_) => Ok(GraphQlReset::Malformed),
    }
}

fn graphql_error_detail(operation: &'static str, errors: &[Value]) -> String {
    let count = errors.len().min(GRAPHQL_ERROR_DIAGNOSTICS_LIMIT);
    let suffix = if errors.len() > GRAPHQL_ERROR_DIAGNOSTICS_LIMIT { "+" } else { "" };
    let mut categories = Vec::new();
    let mut paths = Vec::new();
    let mut signals = Vec::new();
    for error in errors.iter().take(GRAPHQL_ERROR_DIAGNOSTICS_LIMIT) {
        let category = graphql_error_category(error);
        let path = graphql_error_path(operation, error);
        insert_graphql_diagnostic(&mut categories, category);
        insert_graphql_diagnostic(&mut paths, path);
        if category == GRAPHQL_ERROR_UNKNOWN || path == GRAPHQL_ERROR_UNKNOWN {
            insert_graphql_signal(&mut signals, graphql_error_signals(error));
        }
    }
    format!(
        "{GRAPHQL_ERRORS}; operation={operation}; errors={count}{suffix}; categories={}; paths={}; signals={}",
        categories.join("|"),
        paths.join("|"),
        if signals.is_empty() { "none".to_owned() } else { signals.join("|") }
    )
}

fn insert_graphql_diagnostic(values: &mut Vec<&'static str>, value: &'static str) {
    if !values.contains(&value) {
        values.push(value);
    }
}

fn insert_graphql_signal(values: &mut Vec<String>, value: String) {
    if !values.contains(&value) {
        values.push(value);
    }
}

fn envelope_exhaustion(value: &Value) -> Option<ConnectionFailure> {
    let errors = value.get("errors").and_then(Value::as_array)?;
    (!errors.is_empty()
        && errors
            .iter()
            .map(graphql_error_category)
            .all(|category| matches!(category, GRAPHQL_ERROR_INTERNAL | GRAPHQL_ERROR_COMPLEXITY)))
    .then_some(ConnectionFailure::Timeout)
}

fn envelope_refusal(value: &Value) -> Option<(StatusCode, ConnectionFailure)> {
    let mut refusals =
        value.get("errors")?.as_array()?.iter().map(|error| match graphql_error_category(error) {
            GRAPHQL_ERROR_NOT_FOUND => Some((StatusCode::NOT_FOUND, ConnectionFailure::NotFound)),
            GRAPHQL_ERROR_FORBIDDEN
            | GRAPHQL_ERROR_RESOURCE_ACCESS
            | GRAPHQL_ERROR_INSUFFICIENT_SCOPES => {
                Some((StatusCode::FORBIDDEN, ConnectionFailure::Authorization))
            }
            _ => None,
        });
    let first = refusals.next()??;
    refusals.all(|next| next == Some(first)).then_some(first)
}

pub(super) fn graphql_error_category(error: &Value) -> &'static str {
    let error_type = error.get("type").and_then(Value::as_str);
    let error_code = error
        .get("extensions")
        .and_then(Value::as_object)
        .and_then(|extensions| extensions.get("code"))
        .and_then(Value::as_str);
    for value in [error_type, error_code].into_iter().flatten() {
        match value {
            "FORBIDDEN" => return GRAPHQL_ERROR_FORBIDDEN,
            "NOT_FOUND" => return GRAPHQL_ERROR_NOT_FOUND,
            "RATE_LIMITED" => return GRAPHQL_ERROR_RATE_LIMITED,
            "INVALID" => return GRAPHQL_ERROR_INVALID,
            "RESOURCE_NOT_ACCESSIBLE" => return GRAPHQL_ERROR_RESOURCE_ACCESS,
            "MAX_COMPLEXITY" | "MAX_NODE_LIMIT_EXCEEDED" => return GRAPHQL_ERROR_COMPLEXITY,
            "INTERNAL" | "INTERNAL_SERVER_ERROR" => return GRAPHQL_ERROR_INTERNAL,
            _ => {}
        }
    }
    let Some(message) = error.get("message").and_then(Value::as_str) else {
        return GRAPHQL_ERROR_UNKNOWN;
    };
    let message = message.to_ascii_lowercase();
    if message.contains(GRAPHQL_ERROR_REQUIRED_SCOPES_MESSAGE) {
        return GRAPHQL_ERROR_INSUFFICIENT_SCOPES;
    }
    if message.contains(GRAPHQL_ERROR_BAD_CREDENTIALS_MESSAGE)
        || message.contains(GRAPHQL_ERROR_REQUIRES_AUTHENTICATION_MESSAGE)
        || message.contains(GRAPHQL_ERROR_MUST_BE_AUTHENTICATED_MESSAGE)
        || message.contains(GRAPHQL_ERROR_NOT_AUTHORIZED_MESSAGE)
    {
        return GRAPHQL_ERROR_FORBIDDEN;
    }
    if message.contains(GRAPHQL_ERROR_RESOURCE_ACCESS_MESSAGE) {
        return GRAPHQL_ERROR_RESOURCE_ACCESS;
    }
    if message.contains(GRAPHQL_ERROR_VALIDATION_MESSAGE)
        || message.contains(GRAPHQL_ERROR_UNDEFINED_FIELD_MESSAGE)
    {
        return GRAPHQL_ERROR_INVALID;
    }
    if message.contains(GRAPHQL_ERROR_RATE_LIMIT_MESSAGE) {
        return GRAPHQL_ERROR_RATE_LIMITED;
    }
    if message.contains(GRAPHQL_ERROR_COMPLEXITY_MESSAGE)
        || message.contains(GRAPHQL_ERROR_NODE_LIMIT_MESSAGE)
        || message.contains(GRAPHQL_ERROR_RESOURCE_LIMIT_MESSAGE)
    {
        return GRAPHQL_ERROR_COMPLEXITY;
    }
    if message.contains(GRAPHQL_ERROR_INTERNAL_MESSAGE)
        || message.contains(GRAPHQL_ERROR_EXECUTION_MESSAGE)
    {
        return GRAPHQL_ERROR_INTERNAL;
    }
    GRAPHQL_ERROR_UNKNOWN
}

fn graphql_error_signals(error: &Value) -> String {
    let type_present = error.get("type").is_some_and(Value::is_string);
    let code_present = error
        .get("extensions")
        .and_then(Value::as_object)
        .and_then(|extensions| extensions.get("code"))
        .is_some_and(Value::is_string);
    let path_present = error.get("path").is_some_and(Value::is_array);
    let message_present = error.get("message").is_some_and(Value::is_string);
    format!(
        "type:{};code:{};path:{};message:{}",
        if type_present { "present" } else { "absent" },
        if code_present { "present" } else { "absent" },
        if path_present { "present" } else { "absent" },
        if message_present { "present" } else { "absent" }
    )
}

fn graphql_error_path(operation: &'static str, error: &Value) -> &'static str {
    let Some(path) = error.get("path").and_then(Value::as_array) else {
        return GRAPHQL_ERROR_UNKNOWN;
    };
    let fields: Vec<_> =
        path.iter().take(GRAPHQL_ERROR_PATH_SEGMENTS_LIMIT).filter_map(Value::as_str).collect();
    if operation == GRAPHQL_INBOX_OPERATION {
        if fields.starts_with(&["search", "nodes", "author"]) {
            return GRAPHQL_INBOX_AUTHOR_PATH;
        }
        if fields.starts_with(&["search", "nodes", "repository"]) {
            return GRAPHQL_INBOX_REPOSITORY_PATH;
        }
        if fields.starts_with(&["search", "nodes", "labels"]) {
            return GRAPHQL_INBOX_LABELS_PATH;
        }
        if fields.starts_with(&["search", "nodes", "reviewRequests"]) {
            return GRAPHQL_INBOX_REVIEW_REQUESTS_PATH;
        }
        if fields.starts_with(&["search", "nodes", "latestReviews"]) {
            return GRAPHQL_INBOX_LATEST_REVIEWS_PATH;
        }
        if fields.starts_with(&["search"]) {
            return GRAPHQL_INBOX_SEARCH_PATH;
        }
        return GRAPHQL_ERROR_UNKNOWN;
    }
    if operation == GRAPHQL_SYNC_OPERATION {
        if fields.starts_with(&["repository", "pullRequests", "nodes", "author"]) {
            return GRAPHQL_SYNC_AUTHOR_PATH;
        }
        if fields.starts_with(&["repository", "pullRequests", "nodes", "labels"]) {
            return GRAPHQL_SYNC_LABELS_PATH;
        }
        if fields.starts_with(&["repository", "pullRequests", "nodes", "reviewRequests"]) {
            return GRAPHQL_SYNC_REVIEW_REQUESTS_PATH;
        }
        if fields.starts_with(&["repository", "pullRequests", "nodes", "latestReviews"]) {
            return GRAPHQL_SYNC_LATEST_REVIEWS_PATH;
        }
        if fields.starts_with(&["repository"]) {
            return GRAPHQL_SYNC_REPOSITORY_PATH;
        }
        return GRAPHQL_ERROR_UNKNOWN;
    }
    GRAPHQL_ERROR_UNKNOWN
}
