use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use reqwest::Url;
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::IssueRelation;
use shared_types::ci_runs::{CiRunFilter, CiRunState};
use shared_types::forge_repository::ForgeRepositoryQuery;
use shared_types::provider::{
    ProviderIssue, ProviderIssueState, ProviderMergeMethod, ProviderMergeMode,
    ProviderMergeOptions, ProviderPullRequestAction, ProviderReviewerCandidate,
    REVIEWER_CANDIDATE_LIMIT,
};

use crate::contract::{
    capability::{Capability, CapabilitySet, ServerVersion},
    description::{confirm_title, validate_outgoing_description},
    dto::*,
    identity::*,
};
use crate::forgejo_inbox::InboxRows;
use crate::github::{
    GithubAdapter, MAX_PULL_REQUEST_LABELS, MAX_REQUESTED_REVIEWERS, borrow_path, map_page,
    map_write, parse_changed_file, parse_forge_repository, positive_number, pre_send, status_check,
};
use crate::provider_issues::{github_issue, referenced_issue};
use crate::transport::{
    ApiClient,
    conditional::ConditionalFetch,
    origin::{FORGEJO_REST_SUFFIX, InstanceOrigin},
    pagination::{Page, PageCursor},
};
use crate::wire;

pub const MINIMUM_FORGEJO_MAJOR: u64 = 8;
const INVALID_FORGEJO_ORIGINS: &str = "Forgejo API origin must match the web origin with /api/v1";
const UNKNOWN_DRAFT_PREFIX: &str =
    "the title carries no known draft prefix. Change the title on the Forgejo page.";
const DRAFT_TITLE_ONLY: &str = "the title is only a draft prefix. Give the pull request a title.";
const NO_FAILED_RUN: &str =
    "Forgejo has no failed Actions run for this head. An outside check is rerun where it runs.";
const LABELS_NOT_SET: &str = "Forgejo did not set these labels";
const LABEL_SEPARATOR: &str = ", ";
const SCHEDULED_MERGE_EVENT: &str = "pull_scheduled_merge";
const CANCELLED_MERGE_EVENT: &str = "pull_cancel_scheduled_merge";
const DIFF_CACHE_POISONED: &str = "pull request diff cache lock failed";
const DRAFT_TITLE_PREFIX: &str = "WIP: ";
const TITLE_MARKS_DRAFT: &str = "the title would turn the pull request into a draft";
const DRAFT_TITLE_MARKERS: [&str; 2] = ["WIP:", "[WIP]"];
const REFERENCE_EVENTS: [&str; 3] = ["issue_ref", "pull_ref", "comment_ref"];
const MAX_LOGIN_BYTES: usize = 40;
pub(crate) const PULLS_SEGMENT: &str = "pulls";
pub(crate) const FILE_TOO_LARGE_FIELD: &str = "too_large";
const DIFF_SECTION: &str = "\ndiff --git ";
const FIRST_HUNK: &str = "\n@@ ";
const NEW_FILE_PREFIX: &str = "+++ b/";
const OLD_FILE_PREFIX: &str = "--- a/";
const PATCH_FIELD: &str = "patch";

pub struct ForgejoAdapter {
    rest: GithubAdapter,
    diff: Mutex<Option<(Vec<String>, Arc<PullDiff>)>>,
    pub(crate) inbox_rows: Mutex<InboxRows>,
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
        Ok(Self {
            rest: GithubAdapter::with_client(client),
            diff: Mutex::new(None),
            inbox_rows: Mutex::new(InboxRows::new()),
        })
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
            Capability::ReviewCommentEdit,
            Capability::ReviewCommentDelete,
            Capability::ReviewThreadCreate,
            Capability::IssueCommentCreate,
            Capability::ReviewDismiss,
        ])
    }

    pub async fn verify_connection(&self) -> Result<ServerVersion> {
        self.rest.verify_account().await?;
        let release = self.release().await?;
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

    pub(crate) async fn release(&self) -> Result<String> {
        wire::text(&self.client().get(&["version"]).await?, "version")
    }

    pub(crate) async fn pull_at(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
    ) -> Result<(Vec<String>, ChangeRequest)> {
        let expected_head = wire::commit_oid(expected_head, "expected_head")?;
        let number_segment = positive_number(number)?;
        let current = self.rest.change_request(repository, number).await?;
        if current.head_oid != expected_head {
            return Err(wire::review_head_changed());
        }
        let base = self.rest.repository_path(repository).await?;
        Ok((extended(&base, &[PULLS_SEGMENT, &number_segment]), current))
    }

    pub async fn changed_files(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> Result<Page<ChangedFile>> {
        let base = self.rest.repository_path(repository).await?;
        let path = extended(&base, &[PULLS_SEGMENT, &positive_number(number)?, "files"]);
        let known =
            if matches!(cursor, PageCursor::First) { None } else { self.known_diff(&path)? };
        let client = self.client();
        let (diff, before) = match known {
            Some(diff) => (diff, None),
            None => {
                let before = self.rest.change_request(repository, number).await?.head_oid;
                (Arc::new(pull_diff(client, &base, number).await?), Some(before))
            }
        };
        let mut page = client.page(&borrow_path(&path), &client.page_query(), cursor).await?;
        if let Some(before) = before {
            let after = self.rest.change_request(repository, number).await?.head_oid;
            if before != after {
                return Err(wire::review_head_changed());
            }
            *self.diff.lock().map_err(|_| wire::invalid(DIFF_CACHE_POISONED))? =
                Some((path.clone(), Arc::clone(&diff)));
        }
        diff.attach(&mut page.items);
        map_page(page, parse_changed_file)
    }

    fn known_diff(&self, path: &[String]) -> Result<Option<Arc<PullDiff>>> {
        let known = self.diff.lock().map_err(|_| wire::invalid(DIFF_CACHE_POISONED))?;
        Ok(known.as_ref().filter(|(held, _)| held == path).map(|(_, diff)| Arc::clone(diff)))
    }

    pub async fn forge_repositories(
        &self,
        query: &ForgeRepositoryQuery,
    ) -> Result<ForgeRepositoryListing> {
        let client = self.client();
        let mut parameters = client.page_query();
        let page = match (query.search(), query.owner()) {
            (None, None) => {
                client.numbered_page(&["user", "repos"], &parameters, query.page()).await?
            }
            (None, Some(owner)) => {
                client.numbered_page(&["users", owner, "repos"], &parameters, query.page()).await?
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
                client.numbered_page(&["repos", "search"], &parameters, query.page()).await?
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

    pub async fn create_change_request(
        &self,
        repository: &RepositoryIdentity,
        source_branch: &str,
        target_branch: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let title = pre_send(retitled(title.to_owned(), draft))?;
        self.rest
            .create_change_request(repository, source_branch, target_branch, &title, body, draft)
            .await
    }

    pub async fn create_fork_change_request(
        &self,
        repository: &RepositoryIdentity,
        head: (&RepositoryIdentity, &str),
        target_branch: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let title = pre_send(retitled(title.to_owned(), draft))?;
        self.rest
            .create_fork_change_request(repository, head, target_branch, &title, body, draft)
            .await
    }

    pub async fn change_standing(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ChangeStanding> {
        let mut standing = self.rest.change_standing(repository, number).await?;
        let mut path = self.rest.repository_path(repository).await?;
        path.extend(["issues".into(), positive_number(number)?, "timeline".into()]);
        let timeline =
            crate::provider_issues::issue_rows(self.rest.client(), &borrow_path(&path)).await?;
        standing.auto_merge = !timeline.complete;
        for event in &timeline.items {
            match wire::text(event, "type")?.as_str() {
                SCHEDULED_MERGE_EVENT => standing.auto_merge = true,
                CANCELLED_MERGE_EVENT => standing.auto_merge = !timeline.complete,
                _ => {}
            }
        }
        Ok(standing)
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
            ..Default::default()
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
        let (pull, current) = pre_send(self.pull_at(repository, number, expected_head).await)?;
        let client = self.client();
        match request {
            ActionRequest::RerunFailed => {
                self.rerun_failed_runs(repository, &current.head_oid).await
            }
            ActionRequest::Shared => pre_send(Err(unsupported_action())),
            ActionRequest::Merge(method) => {
                let path = extended(&pull, &["merge"]);
                let payload = json!({ "Do": method, "head_commit_id": current.head_oid });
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
            ActionRequest::SetLabels(labels) => {
                let base = pre_send(self.rest.repository_path(repository).await)?;
                let number = pre_send(positive_number(number))?;
                let path = extended(&base, &["issues", &number, "labels"]);
                let outcome = client.put(&borrow_path(&path), json!({ "labels": labels })).await?;
                map_write(outcome, |value| labels_set(value, &labels))
            }
            ActionRequest::Text { title, body } => {
                let title = pre_send(retitled(title, current.draft))?;
                let payload = json!({ "title": title, "body": body });
                map_write(client.patch(&borrow_path(&pull), payload).await?, |value| {
                    confirm_title(value, &title)
                })
            }
            ActionRequest::Draft(wanted) => {
                if current.draft == wanted {
                    return Ok(WriteOutcome::Confirmed(()));
                }
                let title = if wanted {
                    format!("{DRAFT_TITLE_PREFIX}{}", current.title)
                } else {
                    pre_send(ready_title(&current.title).and_then(|title| {
                        title.map(str::to_owned).ok_or_else(|| wire::invalid(UNKNOWN_DRAFT_PREFIX))
                    }))?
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

    async fn rerun_failed_runs(
        &self,
        repository: &RepositoryIdentity,
        head: &str,
    ) -> Result<WriteOutcome<()>> {
        let filter = CiRunFilter {
            commit: Some(head.to_owned()),
            state: Some(CiRunState::Failure),
            ..CiRunFilter::default()
        };
        let listed = pre_send(self.ci_runs(repository, &filter, 1, None).await)?;
        let ConditionalFetch::Fresh { value, .. } = listed else {
            return pre_send(Err(wire::rejected("workflow run list")));
        };
        if value.runs.is_empty() {
            return pre_send(Err(wire::invalid(NO_FAILED_RUN)));
        }
        let total = value.runs.len();
        let mut faulted = None;
        for (restarted, run) in value.runs.iter().enumerate() {
            let stopped = match self.ci_rerun(repository, &run.id).await {
                Ok(WriteOutcome::Confirmed(())) => continue,
                Ok(WriteOutcome::ConfirmedWithFault { fault, .. }) => {
                    faulted = Some(fault);
                    continue;
                }
                Ok(outcome) if restarted == 0 => return Ok(outcome),
                Err(error) if restarted == 0 => return Err(error),
                Ok(WriteOutcome::Uncertain { detail }) => detail,
                Err(error) => error.to_string(),
            };
            let detail = format!("Restarted {restarted} of {total} runs, then: {stopped}");
            return Ok(WriteOutcome::Uncertain { detail });
        }
        Ok(match faulted {
            Some(fault) => WriteOutcome::ConfirmedWithFault { value: (), fault },
            None => WriteOutcome::Confirmed(()),
        })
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
    SetLabels(Vec<String>),
    Draft(bool),
    Text { title: String, body: String },
    RerunFailed,
}

impl ActionRequest {
    fn prepare(action: &ProviderPullRequestAction) -> Result<Self> {
        Ok(match action {
            ProviderPullRequestAction::Close | ProviderPullRequestAction::Reopen => Self::Shared,
            ProviderPullRequestAction::SetLabels { labels } => {
                if labels.len() > MAX_PULL_REQUEST_LABELS {
                    return Err(wire::rejected("labels"));
                }
                let labels = labels.iter().map(|label| wire::bounded_text(label, "label"));
                Self::SetLabels(labels.collect::<Result<_>>()?)
            }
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
            ProviderPullRequestAction::SetText { title, body } => Self::Text {
                title: wire::bounded_text(title, "title")?,
                body: validate_outgoing_description(body)?,
            },
            ProviderPullRequestAction::MarkReady => Self::Draft(false),
            ProviderPullRequestAction::ConvertToDraft => Self::Draft(true),
            ProviderPullRequestAction::RerunFailedChecks => Self::RerunFailed,
            ProviderPullRequestAction::RerunJob { .. }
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

fn labels_set(value: &Value, wanted: &[String]) -> Result<()> {
    let set = wire::root_list(value, "labels")?
        .iter()
        .map(|label| wire::text(label, "name"))
        .collect::<Result<BTreeSet<_>>>()?;
    let missing: Vec<&str> =
        wanted.iter().filter(|label| !set.contains(*label)).map(String::as_str).collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(wire::invalid(&format!("{LABELS_NOT_SET}: {}", missing.join(LABEL_SEPARATOR))))
    }
}

fn ready_title(title: &str) -> Result<Option<&str>> {
    let mut ready = title;
    while let Some(rest) = without_draft_marker(ready) {
        ready = rest;
    }
    if ready.len() == title.len() {
        Ok(None)
    } else if ready.is_empty() {
        Err(wire::invalid(DRAFT_TITLE_ONLY))
    } else {
        Ok(Some(ready))
    }
}

fn retitled(title: String, draft: bool) -> Result<String> {
    match (ready_title(&title)?.is_some(), draft) {
        (false, true) => Ok(format!("{DRAFT_TITLE_PREFIX}{title}")),
        (true, false) => Err(wire::invalid(TITLE_MARKS_DRAFT)),
        (true, true) | (false, false) => Ok(title),
    }
}

fn without_draft_marker(title: &str) -> Option<&str> {
    DRAFT_TITLE_MARKERS.iter().find_map(|marker| {
        let (head, rest) = title.split_at_checked(marker.len())?;
        head.eq_ignore_ascii_case(marker).then(|| rest.trim_start())
    })
}

pub(crate) fn extended(base: &[String], segments: &[&str]) -> Vec<String> {
    base.iter().cloned().chain(segments.iter().map(|segment| (*segment).to_owned())).collect()
}

pub(crate) enum PullDiff {
    Inline,
    Text(String),
    TooLarge,
}

pub(crate) async fn pull_diff(
    client: &ApiClient,
    repository_path: &[String],
    number: u64,
) -> Result<PullDiff> {
    if client.scope().instance().kind() != ProviderKind::Forgejo {
        return Ok(PullDiff::Inline);
    }
    let name = format!("{}.diff", positive_number(number)?);
    let path = extended(repository_path, &[PULLS_SEGMENT, &name]);
    match client.text(&borrow_path(&path)).await {
        Ok(diff) => Ok(PullDiff::Text(String::from_utf8_lossy(&diff).into_owned())),
        Err(Error::ProviderResponseOversized { .. }) => Ok(PullDiff::TooLarge),
        Err(error) => Err(error),
    }
}

impl PullDiff {
    pub(crate) fn attach(&self, files: &mut [Value]) {
        let patches = match self {
            Self::Inline => return,
            Self::Text(diff) => Some(file_patches(diff)),
            Self::TooLarge => None,
        };
        for file in files.iter_mut().filter_map(Value::as_object_mut) {
            let patch = file
                .get("filename")
                .and_then(Value::as_str)
                .and_then(|path| patches.as_ref()?.get(path))
                .copied();
            match patch {
                Some(patch) if patch.len() <= wire::MAX_PATCH_BYTES => {
                    file.insert(PATCH_FIELD.to_owned(), patch.into());
                }
                None if patches.is_some() => {}
                Some(_) | None => {
                    file.insert(FILE_TOO_LARGE_FIELD.to_owned(), true.into());
                }
            }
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
