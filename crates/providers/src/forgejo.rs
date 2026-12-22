use std::collections::{BTreeMap, HashMap};

use futures_util::stream::{self, StreamExt, TryStreamExt};
use reqwest::Url;
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::forge_repository::ForgeRepositoryQuery;
use shared_types::provider::{
    ProviderIssue, ProviderIssueState, ProviderMergeMethod, ProviderMergeMode,
    ProviderMergeOptions, ProviderPullRequestAction, ProviderReviewerCandidate,
    REVIEWER_CANDIDATE_LIMIT,
};
use shared_types::{IssueRelation, PrReviewDecision};

use crate::contract::{
    capability::{Capability, CapabilitySet, ServerVersion},
    dto::*,
    identity::*,
    time::Timestamp,
};
use crate::github::{
    GithubAdapter, MAX_REQUESTED_REVIEWERS, borrow_path, is_review_request, login_or_ghost,
    map_page, map_write, parse_forge_repository, parse_review, positive_number, pre_send,
    status_check,
};
use crate::github_conversation::{GithubConversation, parse_issue_comment, truncated};
use crate::github_mutations::{MutatedNode, comment_body};
use crate::github_review_comment::{
    GithubCommentDetail, GithubReviewComment, GithubReviewThread, GithubThreadDetail,
};
use crate::provider_issues::{comment_rows, github_issue, referenced_issue};
use crate::transport::{
    ApiClient,
    origin::{FORGEJO_REST_SUFFIX, InstanceOrigin},
    pagination::{PAGE_PARAMETER, Page, PageCursor},
};
use crate::wire;

pub const MINIMUM_FORGEJO_MAJOR: u64 = 7;
const INVALID_FORGEJO_ORIGINS: &str = "Forgejo API origin must match the web origin with /api/v1";
const RANGE_COMMENT_UNSUPPORTED: &str =
    "Forgejo review comments cover one line. Shorten the selected range to one line.";
const UNKNOWN_DRAFT_PREFIX: &str =
    "the title carries no known draft prefix. Change the title on the Forgejo page.";
const DRAFT_TITLE_PREFIX: &str = "WIP: ";
const DRAFT_TITLE_MARKERS: [&str; 2] = ["WIP:", "[WIP]"];
const REFERENCE_EVENTS: [&str; 3] = ["issue_ref", "pull_ref", "comment_ref"];
const REVIEW_COMMENT_REQUESTS: usize = 4;
const MAX_COMMENTED_REVIEWS: usize = 500;
const COMMENTED_REVIEWS_SUBJECT: &str = "commented reviews";
const MAX_LOGIN_BYTES: usize = 40;
const THREAD_ID_FIELD: &str = "review thread id";
const THREAD_ID_SEPARATOR: char = ':';
const THREAD_ID_PARTS: usize = 4;
const OLD_SIDE: &str = "old";
const NEW_SIDE: &str = "new";
const DIFF_SECTION: &str = "\ndiff --git ";
const FIRST_HUNK: &str = "\n@@ ";
const NEW_FILE_PREFIX: &str = "+++ b/";
const OLD_FILE_PREFIX: &str = "--- a/";
const PATCH_FIELD: &str = "patch";

pub struct ForgejoAdapter {
    rest: GithubAdapter,
}

impl ForgejoAdapter {
    pub fn new(client: ApiClient) -> Result<Self> {
        let instance = client.scope().instance();
        if instance.kind() != ProviderKind::Forgejo {
            return Err(wire::rejected("provider kind"));
        }
        if instance.origin().canonical()
            != format!("{}{FORGEJO_REST_SUFFIX}", instance.web_origin().canonical())
        {
            return Err(wire::invalid(INVALID_FORGEJO_ORIGINS));
        }
        Ok(Self { rest: GithubAdapter::with_client(client) })
    }

    pub fn rest(&self) -> &GithubAdapter {
        &self.rest
    }

    pub(crate) fn client(&self) -> &ApiClient {
        self.rest.client()
    }

    fn instance(&self) -> &ProviderInstance {
        self.rest.scope().instance()
    }

    pub fn capabilities(&self) -> CapabilitySet {
        CapabilitySet::from_supported(&[
            Capability::RepositoryDiscovery,
            Capability::ChangeRequestList,
            Capability::ChangeRequestSync,
            Capability::ChangeRequestDetail,
            Capability::ChangeRequestDiff,
            Capability::ForkRelationship,
            Capability::DraftChangeRequest,
            Capability::ReviewSummaries,
            Capability::ReviewThreads,
            Capability::ReviewSubmission,
            Capability::InlineComment,
            Capability::CommitStatuses,
            Capability::ServerVersionReport,
            Capability::ReviewCommentReply,
            Capability::IssueCommentCreate,
        ])
    }

    pub async fn verify_connection(&self) -> Result<ServerVersion> {
        self.rest.verify_account().await?;
        let value = self.client().get(&["version"]).await?;
        let release = wire::text(&value, "version")?;
        let version = ServerVersion::SelfHosted { release: release.clone() };
        let major = version.numeric()?.ok_or_else(|| wire::rejected("version"))?.major;
        if major < MINIMUM_FORGEJO_MAJOR {
            return Err(Error::ProviderVersionBelowMinimum {
                provider: ProviderKind::Forgejo.label().to_owned(),
                release,
                minimum: MINIMUM_FORGEJO_MAJOR.to_string(),
            });
        }
        Ok(match self.instance().deployment() {
            Deployment::Cloud => ServerVersion::Cloud,
            Deployment::SelfHosted => version,
        })
    }

    pub async fn forge_repositories(
        &self,
        query: &ForgeRepositoryQuery,
    ) -> Result<ForgeRepositoryListing> {
        let client = self.client();
        let mut parameters = client.page_query();
        parameters.push((PAGE_PARAMETER, query.page().to_string()));
        let page = match (query.search(), query.owner()) {
            (None, None) => client.page(&["user", "repos"], &parameters, PageCursor::First).await?,
            (None, Some(owner)) => {
                client.page(&["users", owner, "repos"], &parameters, PageCursor::First).await?
            }
            (Some(text), owner) => {
                let owner_id = match owner {
                    Some(owner) => {
                        parameters.push(("exclusive", true.to_string()));
                        wire::count(&client.get(&["users", owner]).await?, "id")?.to_string()
                    }
                    None => self.rest.scope().account().as_str().to_owned(),
                };
                parameters.extend([("q", text.to_owned()), ("uid", owner_id)]);
                client.page(&["repos", "search"], &parameters, PageCursor::First).await?
            }
        };
        let page = map_page(page, |value| parse_forge_repository(value, self.instance()))?;
        Ok(ForgeRepositoryListing { has_more: page.next.is_some(), items: page.items })
    }

    pub async fn list_issues(
        &self,
        repository: &RepositoryIdentity,
        cursor: PageCursor,
        state: ProviderIssueState,
    ) -> Result<Page<ProviderIssue>> {
        let path = extended(&self.rest.repository_path(repository).await?, &["issues"]);
        let state = match state {
            ProviderIssueState::Open => "open",
            ProviderIssueState::Closed => "closed",
        };
        let mut query = self.client().page_query();
        query.extend([("type", "issues".to_owned()), ("state", state.to_owned())]);
        let page = self.client().page(&borrow_path(&path), &query, cursor).await?;
        map_page(page, |value| {
            github_issue(value, self.instance(), repository.locator())?
                .ok_or_else(|| wire::rejected("issue type"))
        })
    }

    async fn review_rows(&self, base: &[String], number: &str) -> Result<Vec<Value>> {
        let path = extended(base, &["pulls", number, "reviews"]);
        let mut rows = self.rest.collect_pages(&path, |value| Ok(value.clone())).await?;
        rows.retain(|row| !is_review_request(row));
        Ok(rows)
    }

    pub async fn conversation(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<GithubConversation> {
        let base = self.rest.repository_path(repository).await?;
        let number = positive_number(number)?;
        let comments_path = extended(&base, &["issues", &number, "comments"]);
        let comment_segments = borrow_path(&comments_path);
        let (review_rows, issue_rows) = tokio::try_join!(
            self.review_rows(&base, &number),
            comment_rows(self.client(), &comment_segments)
        )?;
        let mut reviews = Vec::new();
        let mut commented = Vec::new();
        for row in &review_rows {
            let mut review = parse_review(row)?;
            if review.verdict == ReviewVerdict::Pending {
                continue;
            }
            if wire::count(row, "comments_count")? > 0 {
                commented
                    .push(extended(&base, &["pulls", &number, "reviews", &review.id, "comments"]));
            }
            review.node_id = Some(review.id.clone());
            reviews.push(review);
        }
        if commented.len() > MAX_COMMENTED_REVIEWS {
            return Err(truncated(COMMENTED_REVIEWS_SUBJECT, MAX_COMMENTED_REVIEWS));
        }
        let comments: Vec<Value> = stream::iter(commented)
            .map(|path| async move { self.client().get(&borrow_path(&path)).await })
            .buffered(REVIEW_COMMENT_REQUESTS)
            .try_collect()
            .await?;
        Ok(GithubConversation {
            threads: review_threads(&comments)?,
            reviews,
            pending_review: None,
            issue_comments: issue_rows.iter().map(parse_issue_comment).collect::<Result<_>>()?,
        })
    }

    pub async fn review_decision(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<Option<PrReviewDecision>> {
        let base = self.rest.repository_path(repository).await?;
        let mut verdicts = BTreeMap::new();
        for row in self.review_rows(&base, &positive_number(number)?).await? {
            let review = parse_review(&row)?;
            match review.verdict {
                ReviewVerdict::Approved | ReviewVerdict::ChangesRequested => {
                    verdicts.insert(review.author, review.verdict);
                }
                ReviewVerdict::Dismissed => {
                    verdicts.remove(&review.author);
                }
                ReviewVerdict::Commented | ReviewVerdict::Pending => {}
            }
        }
        let given = |wanted| verdicts.values().any(|verdict| *verdict == wanted);
        Ok(if given(ReviewVerdict::ChangesRequested) {
            Some(PrReviewDecision::ChangesRequested)
        } else if given(ReviewVerdict::Approved) {
            Some(PrReviewDecision::Approved)
        } else {
            None
        })
    }

    pub async fn submit_review(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        draft: ReviewDraft,
    ) -> Result<WriteOutcome<ReviewSummary>> {
        let draft = draft.validated()?;
        let expected_head = wire::commit_oid(expected_head, "expected_head")?;
        let event = match draft.verdict {
            ReviewVerdict::Approved => "APPROVED",
            ReviewVerdict::ChangesRequested => "REQUEST_CHANGES",
            ReviewVerdict::Commented => "COMMENT",
            ReviewVerdict::Pending | ReviewVerdict::Dismissed => {
                return Err(wire::rejected("review verdict"));
            }
        };
        let comments = draft
            .comments
            .iter()
            .map(|comment| {
                if comment.start_line.is_some_and(|start| start != comment.line) {
                    return Err(wire::invalid(RANGE_COMMENT_UNSUPPORTED));
                }
                CommentPlace::new(comment.side, comment.line, &comment.path)?.payload(&comment.body)
            })
            .collect::<Result<Vec<_>>>()?;
        if self.rest.change_request(repository, number).await?.head_oid != expected_head
            || draft.commit_oid.as_ref().is_some_and(|oid| oid != &expected_head)
        {
            return Err(wire::review_head_changed());
        }
        let base = self.rest.repository_path(repository).await?;
        let path = extended(&base, &["pulls", &positive_number(number)?, "reviews"]);
        let payload = json!({
            "body": draft.body, "event": event, "commit_id": expected_head, "comments": comments,
        });
        map_write(self.client().post(&borrow_path(&path), payload).await?, parse_review)
    }

    pub async fn reply_to_thread(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        thread_id: &str,
        body: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let (review, place) = pre_send(parse_thread_id(thread_id))?;
        let payload = pre_send(place.payload(&comment_body(body, "body")?))?;
        let number = pre_send(positive_number(number))?;
        let base = pre_send(self.rest.repository_path(repository).await)?;
        let path = extended(&base, &["pulls", &number, "reviews", &review, "comments"]);
        map_write(self.client().post(&borrow_path(&path), payload).await?, created_node)
    }

    pub async fn create_issue_comment(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        body: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let body = comment_body(body, "body")?;
        let number = pre_send(positive_number(number))?;
        let base = pre_send(self.rest.repository_path(repository).await)?;
        let path = extended(&base, &["issues", &number, "comments"]);
        map_write(
            self.client().post(&borrow_path(&path), json!({ "body": body })).await?,
            created_node,
        )
    }

    pub async fn create_change_request(
        &self,
        repository: &RepositoryIdentity,
        source_branch: &str,
        target_branch: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let title = if draft && ready_title(title).is_none() {
            format!("{DRAFT_TITLE_PREFIX}{title}")
        } else {
            title.to_owned()
        };
        self.rest
            .create_change_request(repository, source_branch, target_branch, &title, body, draft)
            .await
    }

    pub async fn merge_options(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
    ) -> Result<ProviderMergeOptions> {
        let base = self.rest.repository_path(repository).await?;
        let segments = borrow_path(&base);
        let (settings, (value, current)) = tokio::try_join!(
            self.client().get(&segments),
            self.rest.pull_request_value(repository, number)
        )?;
        let mut methods = Vec::new();
        for (field, method) in [
            ("allow_merge_commits", ProviderMergeMethod::Merge),
            ("allow_squash_merge", ProviderMergeMethod::Squash),
            ("allow_rebase", ProviderMergeMethod::Rebase),
        ] {
            if wire::optional_flag(&settings, field)? == Some(true) {
                methods.push(method);
            }
        }
        let ready = current.state == ChangeRequestState::Open
            && !current.draft
            && current.head_oid == expected_head
            && wire::optional_flag(&value, "mergeable")? == Some(true)
            && !methods.is_empty();
        Ok(ProviderMergeOptions {
            mode: if ready { ProviderMergeMode::Direct } else { ProviderMergeMode::Blocked },
            methods,
            admin_direct: false,
        })
    }

    pub async fn pull_request_action(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        action: &ProviderPullRequestAction,
    ) -> Result<WriteOutcome<()>> {
        let request = pre_send(ActionRequest::prepare(action))?;
        if matches!(request, ActionRequest::Shared) {
            return self.rest.pull_request_action(repository, number, expected_head, action).await;
        }
        let expected_head = pre_send(wire::commit_oid(expected_head, "expected_head"))?;
        let number_segment = pre_send(positive_number(number))?;
        let current = pre_send(self.rest.change_request(repository, number).await)?;
        if current.head_oid != expected_head {
            return pre_send(Err(wire::review_head_changed()));
        }
        let base = pre_send(self.rest.repository_path(repository).await)?;
        let pull = extended(&base, &["pulls", &number_segment]);
        let client = self.client();
        match request {
            ActionRequest::Shared => pre_send(Err(unsupported_action())),
            ActionRequest::Merge(method) => {
                let path = extended(&pull, &["merge"]);
                let payload = json!({ "Do": method, "head_commit_id": expected_head });
                map_write(client.post(&borrow_path(&path), payload).await?, |_| Ok(()))
            }
            ActionRequest::RequestReviewers(payload) => {
                let path = extended(&pull, &["requested_reviewers"]);
                map_write(client.post(&borrow_path(&path), payload).await?, |_| Ok(()))
            }
            ActionRequest::RemoveReviewers(payload) => {
                let path = extended(&pull, &["requested_reviewers"]);
                let outcome = client.delete_with_payload(&borrow_path(&path), payload).await?;
                map_write(outcome, |_| Ok(()))
            }
            ActionRequest::Draft(wanted) => {
                if current.draft == wanted {
                    return Ok(WriteOutcome::Confirmed(()));
                }
                let title = if wanted {
                    format!("{DRAFT_TITLE_PREFIX}{}", current.title)
                } else {
                    pre_send(
                        ready_title(&current.title)
                            .map(str::to_owned)
                            .ok_or_else(|| wire::invalid(UNKNOWN_DRAFT_PREFIX)),
                    )?
                };
                let payload = json!({ "title": title });
                map_write(client.patch(&borrow_path(&pull), payload).await?, |value| {
                    if wire::optional_flag(value, "draft")? == Some(wanted) {
                        Ok(())
                    } else {
                        Err(wire::rejected("draft"))
                    }
                })
            }
        }
    }

    pub async fn assignable_reviewers(
        &self,
        repository: &RepositoryIdentity,
        query: &str,
    ) -> Result<Vec<ProviderReviewerCandidate>> {
        let query = wire::bounded_text(query, "reviewer query")?.to_lowercase();
        let path = extended(&self.rest.repository_path(repository).await?, &["reviewers"]);
        let found = self.client().get(&borrow_path(&path)).await?;
        let mut candidates = Vec::new();
        for user in wire::root_list(&found, "reviewers")? {
            let login = reviewer_login(&wire::text(user, "login")?)?;
            let name = wire::prose(user, "full_name")?;
            if login.to_lowercase().contains(&query) || name.to_lowercase().contains(&query) {
                let name = if name.is_empty() {
                    None
                } else {
                    Some(wire::bounded_text(&name, "full_name")?)
                };
                candidates.push(ProviderReviewerCandidate { login, name });
            }
            if candidates.len() >= REVIEWER_CANDIDATE_LIMIT as usize {
                break;
            }
        }
        Ok(candidates)
    }
}

enum ActionRequest {
    Shared,
    Merge(&'static str),
    RequestReviewers(Value),
    RemoveReviewers(Value),
    Draft(bool),
}

impl ActionRequest {
    fn prepare(action: &ProviderPullRequestAction) -> Result<Self> {
        Ok(match action {
            ProviderPullRequestAction::Close
            | ProviderPullRequestAction::Reopen
            | ProviderPullRequestAction::SetLabels { .. } => Self::Shared,
            ProviderPullRequestAction::Merge { method } => Self::Merge(match method {
                ProviderMergeMethod::Merge => "merge",
                ProviderMergeMethod::Squash => "squash",
                ProviderMergeMethod::Rebase => "rebase",
            }),
            ProviderPullRequestAction::RequestReviewers { reviewers } => {
                Self::RequestReviewers(reviewers_payload(reviewers)?)
            }
            ProviderPullRequestAction::RemoveReviewers { reviewers } => {
                Self::RemoveReviewers(reviewers_payload(reviewers)?)
            }
            ProviderPullRequestAction::MarkReady => Self::Draft(false),
            ProviderPullRequestAction::ConvertToDraft => Self::Draft(true),
            ProviderPullRequestAction::RerunFailedChecks
            | ProviderPullRequestAction::RerunJob { .. }
            | ProviderPullRequestAction::EnableAutoMerge { .. }
            | ProviderPullRequestAction::DisableAutoMerge
            | ProviderPullRequestAction::Enqueue
            | ProviderPullRequestAction::Dequeue => return Err(unsupported_action()),
        })
    }
}

fn unsupported_action() -> Error {
    Error::Provider {
        provider: ProviderKind::Forgejo.label().to_owned(),
        detail: crate::contract::capability::UNSUPPORTED_CAPABILITY.to_owned(),
    }
}

fn reviewers_payload(reviewers: &[String]) -> Result<Value> {
    if reviewers.is_empty() || reviewers.len() > MAX_REQUESTED_REVIEWERS {
        return Err(wire::rejected("reviewers"));
    }
    let logins = reviewers.iter().map(|login| reviewer_login(login)).collect::<Result<Vec<_>>>()?;
    Ok(json!({ "reviewers": logins }))
}

fn reviewer_login(raw: &str) -> Result<String> {
    let accepted = !raw.is_empty()
        && raw.len() <= MAX_LOGIN_BYTES
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
    if accepted { Ok(raw.to_owned()) } else { Err(wire::rejected("reviewer login")) }
}

fn ready_title(title: &str) -> Option<&str> {
    DRAFT_TITLE_MARKERS.iter().find_map(|marker| {
        let (head, rest) = title.split_at_checked(marker.len())?;
        head.eq_ignore_ascii_case(marker).then(|| rest.trim_start())
    })
}

fn extended(base: &[String], segments: &[&str]) -> Vec<String> {
    base.iter().cloned().chain(segments.iter().map(|segment| (*segment).to_owned())).collect()
}

fn created_node(value: &Value) -> Result<MutatedNode> {
    Ok(MutatedNode { id: wire::count(value, "id")?.to_string() })
}

struct CommentPlace {
    side: DiffSide,
    line: u64,
    path: String,
}

impl CommentPlace {
    fn new(side: DiffSide, line: u64, path: &str) -> Result<Self> {
        if line == 0 {
            return Err(wire::rejected("comment line"));
        }
        Ok(Self { side, line, path: wire::repository_relative_path(path, "comment path")? })
    }

    fn payload(&self, body: &str) -> Result<Value> {
        let body = wire::prose_str(body, "comment body")?;
        let (old, new) = match self.side {
            DiffSide::Original => (self.line, 0),
            DiffSide::Modified => (0, self.line),
        };
        Ok(json!({ "path": self.path, "body": body, "old_position": old, "new_position": new }))
    }
}

fn parse_thread_id(raw: &str) -> Result<(String, CommentPlace)> {
    let parts: Vec<&str> = raw.splitn(THREAD_ID_PARTS, THREAD_ID_SEPARATOR).collect();
    let [review, side, line, path] = parts.as_slice() else {
        return Err(wire::rejected(THREAD_ID_FIELD));
    };
    let side = match *side {
        OLD_SIDE => DiffSide::Original,
        NEW_SIDE => DiffSide::Modified,
        _ => return Err(wire::rejected(THREAD_ID_FIELD)),
    };
    let line = line.parse::<u64>().map_err(|_| wire::rejected(THREAD_ID_FIELD))?;
    Ok((
        wire::positive_number_field(review, THREAD_ID_FIELD)?,
        CommentPlace::new(side, line, path)?,
    ))
}

fn review_threads(responses: &[Value]) -> Result<Vec<GithubReviewThread>> {
    let mut threads: Vec<GithubReviewThread> = Vec::new();
    for response in responses {
        for value in wire::root_list(response, "review comments")? {
            let (id, comment) = parse_review_comment(value)?;
            let resolver = wire::optional_object(value, "resolver")?
                .map(|user| wire::text(user, "login"))
                .transpose()?;
            let index = match threads.iter().position(|thread| thread.id == id) {
                Some(index) => index,
                None => {
                    threads.push(GithubReviewThread {
                        id,
                        resolved: false,
                        detail: GithubThreadDetail {
                            outdated: None,
                            collapsed: None,
                            resolved_by: None,
                            viewer_can_resolve: Some(false),
                            viewer_can_reply: Some(true),
                        },
                        comments: Vec::new(),
                    });
                    threads.len() - 1
                }
            };
            let thread = threads.get_mut(index).ok_or_else(|| wire::rejected("review comments"))?;
            if resolver.is_some() {
                thread.resolved = true;
                thread.detail.resolved_by = resolver;
            }
            thread.comments.push(comment);
        }
    }
    Ok(threads)
}

fn parse_review_comment(value: &Value) -> Result<(String, GithubReviewComment)> {
    let comment_id = wire::count(value, "id")?.to_string();
    let mut detail = GithubCommentDetail::from_rest(value)?;
    detail.node_id = Some(comment_id.clone());
    let path = wire::repository_relative_path_field(value, "path")?;
    let review = wire::count(value, "pull_request_review_id")?;
    let (side, side_label, line) = match wire::count(value, "position")? {
        0 => (DiffSide::Original, OLD_SIDE, wire::count(value, "original_position")?),
        line => (DiffSide::Modified, NEW_SIDE, line),
    };
    let id = format!("{review}:{side_label}:{line}:{path}");
    Ok((
        id,
        GithubReviewComment {
            comment: ReviewComment {
                id: comment_id,
                author: login_or_ghost(value, "user")?,
                body: wire::prose(value, "body")?,
                created_at: Timestamp::from_field(value, "created_at")?,
                anchor: Some(CommentAnchor {
                    path,
                    side,
                    line: (line > 0).then_some(line),
                    commit_oid: wire::optional_commit_oid(value, "commit_id")?,
                }),
                issue_note: false,
            },
            detail,
        },
    ))
}

pub(crate) async fn pull_diff(
    client: &ApiClient,
    repository_path: &[String],
    number: u64,
) -> Result<String> {
    if client.scope().instance().kind() != ProviderKind::Forgejo {
        return Ok(String::new());
    }
    let name = format!("{}.diff", positive_number(number)?);
    let path = extended(repository_path, &["pulls", &name]);
    match client.text(&borrow_path(&path)).await {
        Ok(diff) => Ok(String::from_utf8_lossy(&diff).into_owned()),
        Err(Error::Validation { .. }) => Ok(String::new()),
        Err(error) => Err(error),
    }
}

pub(crate) fn attach_patches(files: &mut [Value], diff: &str) {
    if diff.is_empty() {
        return;
    }
    let patches = file_patches(diff);
    for file in files.iter_mut().filter_map(Value::as_object_mut) {
        let patch = file
            .get("filename")
            .and_then(Value::as_str)
            .and_then(|path| patches.get(path))
            .filter(|patch| patch.len() <= wire::MAX_PATCH_BYTES)
            .map(|patch| Value::from(*patch));
        if let Some(patch) = patch {
            file.insert(PATCH_FIELD.to_owned(), patch);
        }
    }
}

fn file_patches(diff: &str) -> HashMap<&str, &str> {
    let mut patches = HashMap::new();
    for section in diff.split(DIFF_SECTION) {
        let Some((header, _)) = section.split_once(FIRST_HUNK) else {
            continue;
        };
        let named = |prefix: &str| header.lines().find_map(|line| line.strip_prefix(prefix));
        if let Some(path) = named(NEW_FILE_PREFIX).or_else(|| named(OLD_FILE_PREFIX)) {
            let patch = section[header.len()..].trim_matches('\n');
            patches.insert(path.trim_end_matches('\t'), patch);
        }
    }
    patches
}

pub(crate) fn linked_reference(
    value: &Value,
    instance: &ProviderInstance,
) -> Result<Option<(IssueRelation, bool)>> {
    let event = wire::text(value, "type")?;
    if !REFERENCE_EVENTS.contains(&event.as_str()) {
        return Ok(None);
    }
    let Some(issue) = wire::optional_object(value, "ref_issue")? else {
        return Ok(None);
    };
    let is_pull = issue.get("pull_request").is_some_and(Value::is_object);
    Ok(Some((referenced_issue(issue, instance, &event)?, is_pull)))
}

pub fn parse_status(
    value: &Value,
    instance: &ProviderInstance,
    head_oid: &str,
) -> Result<CheckRun> {
    let completed = |conclusion| (CheckStatus::Completed, Some(conclusion));
    let state = match wire::text(value, "status")?.as_str() {
        "pending" => (CheckStatus::Queued, None),
        "success" => completed(CheckConclusion::Success),
        "error" | "failure" => completed(CheckConclusion::Failure),
        "warning" => completed(CheckConclusion::Neutral),
        "skipped" => completed(CheckConclusion::Skipped),
        _ => return Err(wire::rejected("commit status")),
    };
    status_check(value, state, status_link(value, instance.web_origin())?, head_oid)
}

fn status_link(value: &Value, origin: &InstanceOrigin) -> Result<Option<String>> {
    let Some(raw) = wire::optional_raw(value, "target_url")? else {
        return Ok(None);
    };
    if raw.starts_with('/') {
        let base = Url::parse(&origin.canonical()).map_err(|_| wire::rejected("target_url"))?;
        let url = base.join(raw).map_err(|_| wire::rejected("target_url"))?;
        return Ok(origin.contains(&url).then(|| url.to_string()));
    }
    if raw.starts_with("https://") {
        return wire::optional_https_url(value, "target_url");
    }
    Ok(None)
}
