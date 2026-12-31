use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, OnceLock, Weak};

use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use shared_errors::{DispatchPhase, Error, PROVIDER_NOT_FOUND_STATUS, Result};
use shared_types::check_outcome::FORK_PIPELINE_NOT_COUNTED;
use shared_types::provider::{
    ProviderCheckDiagnostic, ProviderCompatibility, ProviderCompatibilityVerdict,
    ProviderDeployment, ProviderIssue, ProviderIssueState, ProviderMergeMethod, ProviderMergeMode,
    ProviderMergeOptions, ProviderModeChange, ProviderPatchGap, ProviderPullRequestAction,
    ProviderReviewerCandidate, REVIEWER_CANDIDATE_LIMIT,
};

use crate::contract::{
    account::verify_account as verify_account_value,
    capability::{Capability, CapabilityOutcome, CapabilitySet, ServerVersion},
    description::{confirm_title, validate_outgoing_description},
    dto::*,
    identity::*,
    time::Timestamp,
};
use crate::deployment;
use crate::github::{
    INTERNAL_VISIBILITY, PRIVATE_VISIBILITY, PUBLIC_VISIBILITY, borrow_path, map_page, map_write,
    page_query, positive_number, pre_send, settle_retarget,
};
use crate::github_mutations::comment_body;
use shared_types::IssueComment;
use shared_types::forge_repository::{ForgeRepositoryQuery, ForgeVisibility};
use shared_types::preview::DeployedPreview;

use crate::provider_issues::{
    IssueReport, RowsReport, comments_of, gitlab_comment, post_issue_comment as post_comment,
    report_comments,
};
use crate::token_scope::TokenWriteAccess;
use crate::transport::{
    ApiClient,
    conditional::ConditionalFetch,
    pagination::{Page, PageCursor},
};
use crate::wire;

use crate::gitlab_sync::parse_people;
pub use crate::gitlab_sync::{
    GitlabCachedChangeSize, GitlabChangeSize, MAX_GITLAB_DIFF_BYTES, MAX_GITLAB_DIFF_PAGES,
    MAX_GITLAB_DIFF_READINESS_RETRIES,
};

pub struct GitlabPipelinePage {
    pub page: Page<CheckRun>,
    pub uncounted: Vec<ProviderCheckDiagnostic>,
    pub superseded: BTreeSet<String>,
}

const DEPLOYMENT_CANDIDATES: usize = 40;
const DEPLOYMENT_SUCCEEDED: &str = "success";
pub const MINIMUM_GITLAB_VERSION: [u32; 2] = [18, 0];
pub const GITLAB_UNAVAILABLE_CAPABILITIES: [Capability; 4] = [
    Capability::ReviewSummaries,
    Capability::CheckRuns,
    Capability::TeamMembership,
    Capability::NativeStacks,
];

const MERGE_PIPELINE_REFS: [&str; 2] = ["merge", "train"];
pub use chrono::NaiveDate as TokenExpiryDay;

const GITLAB_DRAFT_PREFIX: &str = "Draft: ";
const QUICK_ACTION_PREFIX: char = '/';
const CODE_FENCE: &str = "```";
pub const GITLAB_QUICK_ACTION_REFUSED: &str =
    "GitLab would run a line that starts with / as a command. Change that line and send again.";
const MINIMUM_VERSION_SEPARATOR: &str = ".";

const GITLAB_QUERY_STATE_KEY: &str = "state";
const GITLAB_TRANSITION_UNSUPPORTED: &str = "GitLab issues have no not-planned close";
pub(crate) const GITLAB_QUERY_STATE_OPENED: &str = "opened";
const ORDER_BY_PARAMETER: &str = "order_by";
const ACTIVITY_ORDER: &str = "last_activity_at";
const SEARCH_PARAMETER: &str = "search";
const INCLUDE_SUBGROUPS_PARAMETER: &str = "include_subgroups";
const MEMBERSHIP_PARAMETER: &str = "membership";
const TRUE_VALUE: &str = "true";
const GROUPS_SEGMENT: &str = "groups";
const PROJECTS_SEGMENT: &str = "projects";
const GITLAB_QUERY_STATE_CLOSED: &str = "closed";
pub(crate) const GITLAB_QUERY_STATE_ALL: &str = "all";
const GITLAB_QUERY_MERGE_STATUS_RECHECK_KEY: &str = "with_merge_status_recheck";
const GITLAB_QUERY_MERGE_STATUS_RECHECK: &str = "true";
const GITLAB_INCLUDE_RETRIED: &str = "true";
const GITLAB_CAPPED_CHANGES_COUNT: &str = "1000+";
const GITLAB_MERGE_WEB_ROOT: &str = "-";
const GITLAB_MERGE_WEB_SEGMENT: &str = "merge_requests";
const GITLAB_BINARY_ROW_PREFIX: &str = "Binary files ";
const GITLAB_BINARY_ROW_SUFFIX: &str = " differ";
const GITLAB_HUNK_PREFIX: &str = "@@";
const GITLAB_LINE_TYPE_OLD: &str = "old";
const GITLAB_LINE_TYPE_NEW: &str = "new";
const GITLAB_OLD_LINE_KEY: &str = "old_line";
const GITLAB_NEW_LINE_KEY: &str = "new_line";

const GITLAB_ORDER_BY_KEY: &str = "order_by";
const GITLAB_ORDER_BY_CREATED_AT: &str = "created_at";
const GITLAB_SORT_KEY: &str = "sort";
const GITLAB_LABEL_DETAILS_KEY: &str = "with_labels_details";
const GITLAB_LABEL_DETAILS_ENABLED: &str = "true";
const GITLAB_SORT_ASCENDING: &str = "asc";
const GITLAB_UPDATED_AT_FIELD: &str = "updated_at";
const GITLAB_SORT_DESCENDING: &str = "desc";
const GITLAB_PER_PAGE_KEY: &str = "per_page";
const GITLAB_NEWEST_NOTE_ONLY: &str = "1";
const GITLAB_NOTES_PROBE_FIELD: &str = "notes";
const GITLAB_SERVER_DATE_FIELD: &str = "Date";

const GITLAB_WRITE_SCOPE: &str = "api";
const TOKEN_SELF_PATH: [&str; 2] = ["personal_access_tokens", "self"];
const TOKEN_EXPIRY_FIELD: &str = "expires_at";
const TOKEN_SCOPES_FIELD: &str = "scopes";
const TOKEN_INTROSPECTION_ABSENT_STATUS: u16 = PROVIDER_NOT_FOUND_STATUS;

const MAX_GITLAB_REVIEW_NOTE_PAGES: usize = 100;
const GITLAB_DIFF_REFS_PENDING: &str = "GitLab has not refreshed the merge request diff for the pushed head yet; retry the submission shortly";
const GITLAB_DRAFT_NOTES_PENDING: &str = "the merge request has unpublished GitLab draft notes from this account; delete them on GitLab without publishing them, then submit again";
const GITLAB_DRAFT_CLEANUP_FAILED: &str = "created GitLab draft notes could not all be discarded";
const GITLAB_DRAFT_ID_UNATTRIBUTED: &str =
    "a GitLab draft note could not be attributed to this submission";
const GITLAB_NO_DRAFT_NOTES: &str = "a GitLab review submission needs at least one note";
const GITLAB_PAGE_LIMIT: &str = "GitLab results exceed the page limit";
const GITLAB_REVIEW_LOCK_OPERATION: &str = "gitlab_review_lock";
const GITLAB_REVIEW_LOCK_SUBJECT: &str = "gitlab_review_submissions";

type ChangedFilesRequest = (Vec<String>, Vec<(&'static str, String)>);
type ReviewLockKey = (AccountScope, RemoteRepositoryId, u64);
type ReviewLockRegistry = tokio::sync::Mutex<HashMap<ReviewLockKey, Weak<tokio::sync::Mutex<()>>>>;
static REVIEW_LOCKS: OnceLock<ReviewLockRegistry> = OnceLock::new();

const GITLAB_TRAIN_DEQUEUE: &str = "leave a GitLab merge train by cancelling auto-merge";
const GITLAB_TRAIN_REQUIRED: &str =
    "this project merges through its merge train; add the merge request to the train";
const GITLAB_SQUASH_SET: &str =
    "this merge request is set to squash; merge with squash or turn squash off in GitLab";
const GITLAB_NOTHING_RUNNING: &str =
    "no pipeline is running, so GitLab would merge at once; run the merge command for that";
const GITLAB_NOT_SCHEDULED: &str = "auto-merge is not set on this merge request";
const GITLAB_CANCEL_REFUSED: &str =
    "GitLab could not cancel auto-merge; the merge request may already be merged";
const GITLAB_MERGED_AT_ONCE: &str = "GitLab merged the merge request at once";
const GITLAB_REBASE_MERGE_UNSUPPORTED: &str =
    "GitLab applies the merge method from the project settings; a rebase merge cannot be requested";
const GITLAB_TITLE_MARKS_DRAFT: &str = "the title would turn the merge request into a draft";
const GITLAB_NOT_A_DRAFT: &str = "the merge request is not a draft";
const GITLAB_ALREADY_A_DRAFT: &str = "the merge request is already a draft";
const GITLAB_DRAFT_MARKER_UNSUPPORTED: &str =
    "the merge request draft marker cannot be removed from its title";
const GITLAB_NO_HEAD_PIPELINE: &str = "the merge request has no head pipeline to rerun";
const GITLAB_REVIEWERS_INVALID: &str = "the reviewer list is empty or exceeds the reviewer limit";
const GITLAB_REVIEWER_UNRESOLVED: &str =
    "a requested reviewer does not match exactly one GitLab user";
const GITLAB_LABEL_INVALID: &str = "a label name is empty, too long or contains a comma";
const GITLAB_LABELS_EXCEED_LIMIT: &str = "the label list exceeds the label limit";
const GITLAB_DRAFT_MARKERS: [&str; 3] = ["draft:", "[draft]", "(draft)"];
const GITLAB_STATE_MERGED: &str = "merged";
const GITLAB_STATE_CLOSED: &str = "closed";
const GITLAB_STATE_OPENED: &str = "opened";
const GITLAB_STATE_EVENT_CLOSE: &str = "close";
const GITLAB_STATE_EVENT_REOPEN: &str = "reopen";
const GITLAB_MERGE_SEGMENT: &str = "merge";
const GITLAB_CANCEL_AUTO_MERGE_SEGMENT: &str = "cancel_merge_when_pipeline_succeeds";
const GITLAB_SCHEDULED_FIELD: &str = "merge_when_pipeline_succeeds";
const GITLAB_FAST_FORWARD_METHOD: &str = "ff";
const GITLAB_TRAINS_FIELD: &str = "merge_trains_enabled";
const GITLAB_TRAIN_SKIP_FIELD: &str = "merge_trains_skip_train_allowed";
const GITLAB_TRAIN_ENFORCEMENT_FIELD: &str = "merge_train_enforcement";
const GITLAB_TRAIN_ENFORCED_FOR_ALL: &str = "enforce_for_all_users";
const GITLAB_TRAIN_OWNERS_ONLY: &str = "enforce_with_owner_override";
const GITLAB_ACTIVE_PIPELINE: [&str; 6] =
    ["created", "waiting_for_resource", "preparing", "pending", "running", "scheduled"];
const GITLAB_CHILD_PIPELINE_SOURCE: &str = "parent_pipeline";
const GITLAB_PIPELINES_SEGMENT: &str = "pipelines";
const GITLAB_RETRY_SEGMENT: &str = "retry";
const GITLAB_JOBS_SEGMENT: &str = "jobs";
const GITLAB_USERS_SEGMENT: &str = "users";
const GITLAB_USERNAME_QUERY_KEY: &str = "username";
const GITLAB_MEMBERS_SEGMENT: &str = "members";
const GITLAB_ALL_SEGMENT: &str = "all";
const GITLAB_MEMBER_QUERY_KEY: &str = "query";
const MAX_GITLAB_ACTION_REVIEWERS: usize = 100;
const MAX_GITLAB_ACTION_LABELS: usize = 100;
const MAX_GITLAB_LABEL_BYTES: usize = 255;
const MAX_GITLAB_USERNAME_BYTES: usize = 255;
const GITLAB_LABEL_SEPARATOR: &str = ",";
const GITLAB_USERNAME_EXTRA_CHARS: [char; 3] = ['_', '-', '.'];

const GUEST_ACCESS: u64 = 10;
const REPORTER_ACCESS: u64 = 20;
const DEVELOPER_ACCESS: u64 = 30;
const MAINTAINER_ACCESS: u64 = 40;
const OWNER_ACCESS: u64 = 50;

pub struct GitlabAdapter {
    client: ApiClient,
    token_access: tokio::sync::Mutex<Option<TokenWriteAccess>>,
}

pub struct AuthenticatedUser {
    pub username: String,
    pub server_unix_seconds: Option<i64>,
}

pub struct ReviewHeadReading {
    pub tip: String,
    pub diff_refs_head: String,
}

fn note_body(body: &str) -> Result<&str> {
    ReviewDraft {
        body: body.into(),
        verdict: ReviewVerdict::Commented,
        commit_oid: None,
        comments: Vec::new(),
    }
    .validated()?;
    Ok(body)
}

fn note_id(id: &str) -> Result<String> {
    positive_number(id.parse().map_err(|_| wire::rejected("note id"))?)
}

fn discussion_id(id: &str) -> Result<&str> {
    if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        Ok(id)
    } else {
        Err(wire::rejected("discussion id"))
    }
}

pub struct GitlabDraftNote {
    payload: Value,
}

impl GitlabDraftNote {
    pub fn body(text: &str) -> Result<Self> {
        Ok(Self { payload: json!({"note":note_body(text)?}) })
    }

    pub fn inline(
        version: &DiffVersion,
        comment: DraftComment,
        previous_path: Option<&str>,
        patch: Option<&str>,
    ) -> Result<Self> {
        ReviewDraft {
            body: String::new(),
            verdict: ReviewVerdict::Commented,
            commit_oid: None,
            comments: vec![comment.clone()],
        }
        .validated()?;
        let base = version.base_oid.as_ref().ok_or_else(|| wire::rejected("diff base SHA"))?;
        let start = version.start_oid.as_ref().ok_or_else(|| wire::rejected("diff start SHA"))?;
        wire::commit_oid(base, "base_sha")?;
        wire::commit_oid(start, "start_sha")?;
        wire::commit_oid(&version.head_oid, "head_sha")?;
        if comment.line == 0 {
            return Err(wire::rejected("comment line"));
        }
        let file = wire::repository_relative_path(&comment.path, "comment path")?;
        let old_path = match previous_path {
            Some(path) => wire::repository_relative_path(path, "previous comment path")?,
            None => file.clone(),
        };
        let patch = patch.ok_or_else(|| wire::rejected("comment patch"))?;
        let target = locate_line(patch, comment.side, comment.line)?;
        let mut position = json!({"position_type":"text","base_sha":base,"head_sha":version.head_oid,"start_sha":start,"old_path":old_path,"new_path":file});
        target.write_lines(&mut position);
        if let Some(start_line) = comment.start_line.filter(|start| *start != comment.line) {
            if start_line == 0 || start_line > comment.line {
                return Err(wire::rejected("comment start line"));
            }
            let start_target = locate_line(patch, comment.side, start_line)?;
            position["line_range"] = json!({
                "start": start_target.range_end(&file),
                "end": target.range_end(&file),
            });
        }
        Ok(Self { payload: json!({"note":comment.body,"position":position}) })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PatchLineKind {
    Added,
    Removed,
    Context,
}

struct PatchLine {
    kind: PatchLineKind,
    old: u64,
    new: u64,
}

impl PatchLine {
    fn write_lines(&self, target: &mut Value) {
        if self.kind != PatchLineKind::Added {
            target[GITLAB_OLD_LINE_KEY] = json!(self.old);
        }
        if self.kind != PatchLineKind::Removed {
            target[GITLAB_NEW_LINE_KEY] = json!(self.new);
        }
    }

    fn range_end(&self, file: &str) -> Value {
        let line_type = match self.kind {
            PatchLineKind::Added => json!(GITLAB_LINE_TYPE_NEW),
            PatchLineKind::Removed => json!(GITLAB_LINE_TYPE_OLD),
            PatchLineKind::Context => Value::Null,
        };
        let mut end = json!({
            "line_code": format!("{:x}_{}_{}", Sha1::digest(file.as_bytes()), self.old, self.new),
            "type": line_type,
        });
        self.write_lines(&mut end);
        end
    }
}

fn hunk_start(header: &str) -> Result<(u64, u64)> {
    let mut fields = header
        .strip_prefix(GITLAB_HUNK_PREFIX)
        .ok_or_else(|| wire::rejected("comment patch hunk"))?
        .split_whitespace();
    let mut start = |marker: char| -> Result<u64> {
        fields
            .next()
            .and_then(|field| field.strip_prefix(marker))
            .and_then(|field| field.split(',').next())
            .and_then(|digits| digits.parse().ok())
            .ok_or_else(|| wire::rejected("comment patch hunk"))
    };
    let old = start('-')?;
    let new = start('+')?;
    Ok((old, new))
}

fn locate_line(patch: &str, side: DiffSide, line: u64) -> Result<PatchLine> {
    let mut counters: Option<(u64, u64)> = None;
    for row in patch.lines() {
        if row.starts_with(GITLAB_HUNK_PREFIX) {
            counters = Some(hunk_start(row)?);
            continue;
        }
        let Some((old, new)) = counters.as_mut() else {
            continue;
        };
        let (kind, advances_old, advances_new) = match row.chars().next() {
            Some('+') => (PatchLineKind::Added, false, true),
            Some('-') => (PatchLineKind::Removed, true, false),
            Some('\\') => continue,
            _ => (PatchLineKind::Context, true, true),
        };
        let found = PatchLine { kind, old: *old, new: *new };
        let matches = match side {
            DiffSide::Original => advances_old && found.old == line,
            DiffSide::Modified => advances_new && found.new == line,
        };
        if matches {
            return Ok(found);
        }
        if advances_old {
            *old = old.checked_add(1).ok_or_else(|| wire::rejected("comment patch hunk"))?;
        }
        if advances_new {
            *new = new.checked_add(1).ok_or_else(|| wire::rejected("comment patch hunk"))?;
        }
    }
    Err(wire::rejected("comment line"))
}

pub struct GitlabCompatibility {
    pub version: ServerVersion,
    pub verdict: ProviderCompatibilityVerdict,
    pub supported: CapabilitySet,
    pub unavailable: &'static [Capability],
}

pub fn gitlab_capabilities() -> CapabilitySet {
    CapabilitySet::from_supported(&[
        Capability::RepositoryDiscovery,
        Capability::ChangeRequestList,
        Capability::ChangeRequestSync,
        Capability::ChangeRequestDetail,
        Capability::ChangeRequestDiff,
        Capability::ForkRelationship,
        Capability::DraftChangeRequest,
        Capability::ReviewThreads,
        Capability::ReviewThreadCreate,
        Capability::ReviewThreadResolve,
        Capability::ReviewCommentReply,
        Capability::ReviewCommentEdit,
        Capability::ReviewCommentDelete,
        Capability::IssueCommentCreate,
        Capability::ReviewSubmission,
        Capability::InlineComment,
        Capability::Approvals,
        Capability::Pipelines,
        Capability::CommitStatuses,
        Capability::CommitPullRequests,
        Capability::ServerVersionReport,
        Capability::JobLogs,
    ])
}

pub fn minimum_version_label() -> String {
    MINIMUM_GITLAB_VERSION.map(|part| part.to_string()).join(MINIMUM_VERSION_SEPARATOR)
}

fn compatibility_report(
    version: &ServerVersion,
    verdict: ProviderCompatibilityVerdict,
) -> ProviderCompatibility {
    ProviderCompatibility {
        verdict,
        minimum_version: minimum_version_label(),
        server_version: version.release().map(str::to_owned),
        unavailable_capabilities: GITLAB_UNAVAILABLE_CAPABILITIES
            .iter()
            .copied()
            .filter_map(Capability::provider_capability)
            .collect(),
    }
}

fn verdict_for(version: &ServerVersion) -> Result<ProviderCompatibilityVerdict> {
    match version {
        ServerVersion::Undisclosed => Ok(ProviderCompatibilityVerdict::Unverified),
        _ if version.at_least(&MINIMUM_GITLAB_VERSION)? => {
            Ok(ProviderCompatibilityVerdict::Compatible)
        }
        _ => Ok(ProviderCompatibilityVerdict::BelowMinimum),
    }
}

pub fn account_compatibility(
    deployment: ProviderDeployment,
    release: Option<&str>,
) -> Result<ProviderCompatibility> {
    let version = match (deployment, release) {
        (ProviderDeployment::Cloud, _) => ServerVersion::Cloud,
        (ProviderDeployment::SelfHosted, Some(release)) => {
            ServerVersion::SelfHosted { release: release.to_owned() }
        }
        (ProviderDeployment::SelfHosted, None) => ServerVersion::Undisclosed,
    };
    let verdict = verdict_for(&version)?;
    Ok(compatibility_report(&version, verdict))
}

impl GitlabCompatibility {
    pub fn assess(version: ServerVersion) -> Result<Self> {
        let verdict = verdict_for(&version)?;
        if verdict == ProviderCompatibilityVerdict::BelowMinimum {
            return Err(Error::ProviderVersionBelowMinimum {
                provider: ProviderKind::GitLab.label().to_owned(),
                release: version
                    .release()
                    .map(str::to_owned)
                    .ok_or_else(|| wire::rejected("server version"))?,
                minimum: minimum_version_label(),
            });
        }
        Ok(Self {
            version,
            verdict,
            supported: gitlab_capabilities(),
            unavailable: &GITLAB_UNAVAILABLE_CAPABILITIES,
        })
    }

    pub fn report(&self) -> ProviderCompatibility {
        compatibility_report(&self.version, self.verdict)
    }
}

impl GitlabAdapter {
    pub fn new(client: ApiClient) -> Result<Self> {
        if client.scope().instance().kind() != ProviderKind::GitLab {
            return Err(wire::rejected("provider kind"));
        }
        client.scope().instance().origin().gitlab_graphql_url()?;
        Ok(Self { client, token_access: tokio::sync::Mutex::new(None) })
    }
    pub fn save_credential(
        &self,
        store: &dyn crate::contract::auth::ApiCredentialStore,
    ) -> Result<()> {
        self.client.save_credential(store)
    }

    pub(crate) fn client(&self) -> &ApiClient {
        &self.client
    }

    pub fn scope(&self) -> &AccountScope {
        self.client.scope()
    }
    pub fn capabilities(&self) -> CapabilitySet {
        gitlab_capabilities()
    }
    pub async fn viewer_teams(&self) -> Result<shared_types::ViewerTeamsOutcome> {
        Ok(shared_types::ViewerTeamsOutcome::Unavailable(
            shared_types::PrTeamMembershipUnavailableReason::UnsupportedProvider,
        ))
    }

    async fn read_server_version(&self) -> Result<ServerVersion> {
        self.verify_account().await?;
        if self.scope().instance().deployment() == Deployment::Cloud {
            return Ok(ServerVersion::Cloud);
        }
        let value = self.client.get(&["version"]).await?;
        let release = wire::text(&value, "version")?;
        Ok(ServerVersion::SelfHosted { release })
    }

    pub async fn verify_connection(&self) -> Result<ServerVersion> {
        Ok(GitlabCompatibility::assess(self.read_server_version().await?)?.version)
    }

    pub async fn verify_compatibility(&self) -> Result<GitlabCompatibility> {
        GitlabCompatibility::assess(self.read_server_version().await?)
    }

    pub async fn verify_account(&self) -> Result<AccountId> {
        let value = self.client.get(&["user"]).await?;
        verify_account_value(&value, self.scope())
    }
    pub async fn token_write_access(&self) -> Result<TokenWriteAccess> {
        if let Some(session) = self.client.session() {
            return Ok(Self::access_from_scopes(session.scopes().iter().map(String::as_str)));
        }
        let mut known = self.token_access.lock().await;
        if let Some(access) = *known {
            return Ok(access);
        }
        let access = match self.client.get(&TOKEN_SELF_PATH).await {
            Ok(value) => {
                let scopes = wire::list(&value, TOKEN_SCOPES_FIELD)?
                    .iter()
                    .map(|scope| scope.as_str().ok_or_else(|| wire::rejected(TOKEN_SCOPES_FIELD)))
                    .collect::<Result<Vec<&str>>>()?;
                Self::access_from_scopes(scopes)
            }
            Err(Error::ProviderResponse {
                status_code: TOKEN_INTROSPECTION_ABSENT_STATUS, ..
            }) => TokenWriteAccess::Unverifiable,
            Err(other) => return Err(other),
        };
        *known = Some(access);
        Ok(access)
    }

    pub async fn token_expiry(&self) -> Result<Option<TokenExpiryDay>> {
        if self.client.session().is_some() {
            return Ok(None);
        }
        let value = match self.client.get(&TOKEN_SELF_PATH).await {
            Ok(value) => value,
            Err(Error::ProviderResponse {
                status_code: TOKEN_INTROSPECTION_ABSENT_STATUS, ..
            }) => return Ok(None),
            Err(other) => return Err(other),
        };
        wire::optional_text(&value, TOKEN_EXPIRY_FIELD)?
            .map(|day| day.parse().map_err(|_| wire::rejected(TOKEN_EXPIRY_FIELD)))
            .transpose()
    }

    fn access_from_scopes<'a>(scopes: impl IntoIterator<Item = &'a str>) -> TokenWriteAccess {
        TokenWriteAccess::from_scope_verdict(
            scopes.into_iter().any(|scope| scope == GITLAB_WRITE_SCOPE),
        )
    }

    pub async fn repositories(&self, cursor: PageCursor) -> Result<Page<RepositorySummary>> {
        let mut query = page_query();
        query.push(("membership", "true".into()));
        map_page(self.client.page(&["projects"], &query, cursor).await?, |value| {
            parse_repository(value, self.scope().instance())
        })
    }
    pub async fn forge_repositories(
        &self,
        query: &ForgeRepositoryQuery,
    ) -> Result<ForgeRepositoryListing> {
        let mut parameters = page_query();
        parameters.push((ORDER_BY_PARAMETER, ACTIVITY_ORDER.to_owned()));
        if let Some(search) = query.search() {
            parameters.push((SEARCH_PARAMETER, search.to_owned()));
        }
        let page = match query.owner() {
            Some(owner) => {
                let group = [GROUPS_SEGMENT, owner, PROJECTS_SEGMENT];
                let user = [GITLAB_USERS_SEGMENT, owner, PROJECTS_SEGMENT];
                let mut grouped = parameters.clone();
                grouped.push((INCLUDE_SUBGROUPS_PARAMETER, TRUE_VALUE.to_owned()));
                match self.client.numbered_page(&group, &grouped, query.page()).await {
                    Err(Error::ProviderResponse {
                        status_code: PROVIDER_NOT_FOUND_STATUS, ..
                    }) => self.client.numbered_page(&user, &parameters, query.page()).await?,
                    listed => listed?,
                }
            }
            None => {
                parameters.push((MEMBERSHIP_PARAMETER, TRUE_VALUE.to_owned()));
                self.client.numbered_page(&[PROJECTS_SEGMENT], &parameters, query.page()).await?
            }
        };
        let has_more = page.next.is_some();
        let items = page
            .items
            .iter()
            .map(|value| parse_forge_repository(value, self.scope().instance()))
            .collect::<Result<Vec<_>>>()?;
        Ok(ForgeRepositoryListing { items, has_more })
    }
    pub async fn branch_protected(
        &self,
        repository: &RepositoryIdentity,
        branch: &str,
    ) -> Result<bool> {
        let mut path = self.repository_path(repository)?;
        path.extend(["repository".to_owned(), "branches".to_owned(), branch.to_owned()]);
        let value = self.client.get(&borrow_path(&path)).await?;
        wire::flag(&value, "protected")
    }

    pub async fn repository(&self, locator: &RepositoryLocator) -> Result<RepositorySummary> {
        parse_repository(
            &self.client.get(&["projects", &locator.full_path()]).await?,
            self.scope().instance(),
        )
    }
    pub async fn repository_within_token_scope(
        &self,
        locator: &RepositoryLocator,
    ) -> Result<RepositorySummary> {
        let summary = self.repository(locator).await?;
        self.clamp_to_token_scope(summary).await
    }
    pub async fn repository_by_remote_id(
        &self,
        remote_id: &RemoteRepositoryId,
    ) -> Result<RepositorySummary> {
        let summary = parse_repository(
            &self.client.get(&["projects", remote_id.as_str()]).await?,
            self.scope().instance(),
        )?;
        if &summary.remote_id != remote_id {
            return Err(Error::ProviderResponseField {
                field_path: "repository remote id".to_owned(),
            });
        }
        Ok(summary)
    }
    pub async fn repository_by_remote_id_within_token_scope(
        &self,
        remote_id: &RemoteRepositoryId,
    ) -> Result<RepositorySummary> {
        let summary = self.repository_by_remote_id(remote_id).await?;
        self.clamp_to_token_scope(summary).await
    }
    async fn clamp_to_token_scope(
        &self,
        mut summary: RepositorySummary,
    ) -> Result<RepositorySummary> {
        if !self.token_write_access().await?.permits_write() {
            summary.permissions.write = false;
            summary.permissions.review = false;
            summary.permissions.administer = false;
        }
        Ok(summary)
    }
    pub(crate) fn repository_path(&self, repository: &RepositoryIdentity) -> Result<Vec<String>> {
        if repository.scope() != self.scope() {
            return Err(wire::rejected("repository account scope"));
        }
        Ok(vec!["projects".into(), repository.remote_id().as_str().to_string()])
    }
    pub async fn list_change_requests(
        &self,
        repository: &RepositoryIdentity,
        cursor: PageCursor,
    ) -> Result<Page<ChangeRequest>> {
        self.list_change_requests_with_state(repository, cursor, GITLAB_QUERY_STATE_OPENED).await
    }

    pub async fn list_change_requests_from(
        &self,
        repository: &RepositoryIdentity,
        (_, branch): (&str, &str),
        cursor: PageCursor,
    ) -> Result<Page<ChangeRequest>> {
        let mut path = self.repository_path(repository)?;
        path.push("merge_requests".into());
        let mut query = gitlab_merge_requests_query(GITLAB_QUERY_STATE_OPENED);
        query.push(("source_branch", branch.to_owned()));
        map_page(self.client.page(&borrow_path(&path), &query, cursor).await?, |value| {
            parse_change_request(value, self.scope().instance(), repository)
        })
    }

    pub async fn list_all_change_requests(
        &self,
        repository: &RepositoryIdentity,
        cursor: PageCursor,
    ) -> Result<Page<ChangeRequest>> {
        self.list_change_requests_with_state(repository, cursor, GITLAB_QUERY_STATE_ALL).await
    }

    async fn list_change_requests_with_state(
        &self,
        repository: &RepositoryIdentity,
        cursor: PageCursor,
        state: &'static str,
    ) -> Result<Page<ChangeRequest>> {
        let mut path = self.repository_path(repository)?;
        path.push("merge_requests".into());
        let query = gitlab_merge_requests_query(state);
        let mut page =
            map_page(self.client.page(&borrow_path(&path), &query, cursor).await?, |value| {
                parse_change_request(value, self.scope().instance(), repository)
            })?;
        page.items.sort_unstable_by(|left, right| {
            (&left.created_at, left.number).cmp(&(&right.created_at, right.number))
        });
        Ok(page)
    }

    pub async fn list_issues(
        &self,
        repository: &RepositoryIdentity,
        cursor: PageCursor,
        state: ProviderIssueState,
    ) -> Result<Page<ProviderIssue>> {
        let mut path = self.repository_path(repository)?;
        path.push("issues".into());
        let query = [
            ("per_page", crate::transport::pagination::DEFAULT_PAGE_SIZE.to_string()),
            (
                "state",
                match state {
                    ProviderIssueState::Open => GITLAB_QUERY_STATE_OPENED,
                    ProviderIssueState::Closed => GITLAB_QUERY_STATE_CLOSED,
                }
                .to_owned(),
            ),
        ];
        map_page(self.client.page(&borrow_path(&path), &query, cursor).await?, |value| {
            crate::provider_issues::gitlab_issue(
                value,
                self.scope().instance(),
                repository.locator(),
            )
        })
    }
    pub async fn issue(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        report: &IssueReport,
    ) -> Result<ProviderIssue> {
        let issue = self.reference_issue(repository, number).await?;
        self.issue_with_details(repository, issue, report).await
    }

    pub async fn reference_issue(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ProviderIssue> {
        let mut path = self.repository_path(repository)?;
        path.extend(["issues".into(), positive_number(number)?]);
        let value = self.client.get(&borrow_path(&path)).await?;
        let issue = crate::provider_issues::gitlab_issue(
            &value,
            self.scope().instance(),
            repository.locator(),
        )?;
        if issue.number != number {
            return Err(wire::rejected("issue number"));
        }
        Ok(issue)
    }

    pub async fn transition_issue(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        transition: shared_types::provider::ProviderIssueTransition,
    ) -> Result<ProviderIssue> {
        use shared_types::provider::ProviderIssueTransition as Transition;
        let state_event = match transition {
            Transition::Reopen => GITLAB_STATE_EVENT_REOPEN,
            Transition::Close => GITLAB_STATE_EVENT_CLOSE,
            Transition::CloseNotPlanned => {
                return Err(Error::Validation { reason: GITLAB_TRANSITION_UNSUPPORTED.to_owned() });
            }
        };
        let mut path = pre_send(self.repository_path(repository))?;
        path.extend(["issues".into(), pre_send(positive_number(number))?]);
        let outcome =
            self.client.put(&borrow_path(&path), json!({ "state_event": state_event })).await?;
        crate::provider_issues::settled_transition(
            outcome,
            |value| {
                crate::provider_issues::gitlab_issue(
                    value,
                    self.scope().instance(),
                    repository.locator(),
                )
            },
            number,
            transition,
            self.scope().instance().kind(),
        )
    }

    pub async fn comment_on_issue(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        body: &str,
    ) -> Result<WriteOutcome<IssueComment>> {
        let body = pre_send(comment_body(body, "body"))?;
        let path = pre_send(self.repository_path(repository))?;
        let number = pre_send(positive_number(number))?;
        let outcome = post_comment(&self.client, path, number, "notes", body).await?;
        map_write(outcome, |value| gitlab_comment(value)?.ok_or_else(|| wire::rejected("comment")))
    }

    async fn issue_with_details(
        &self,
        repository: &RepositoryIdentity,
        mut issue: ProviderIssue,
        report: &IssueReport,
    ) -> Result<ProviderIssue> {
        let mut path = self.repository_path(repository)?;
        path.extend(["issues".into(), positive_number(issue.number)?]);
        let arrived = |rows: &[Value]| report_comments(&issue, rows, gitlab_comment, report);
        let (notes, links, pulls) = tokio::try_join!(
            self.issue_detail_rows(&path, "notes", &arrived),
            self.issue_detail_rows(&path, "links", &|_| Ok(())),
            self.issue_detail_rows(&path, "related_merge_requests", &|_| Ok(())),
        )?;
        let complete = notes.complete && links.complete && pulls.complete;
        let comments = comments_of(&notes.items, gitlab_comment)?;
        let relations = |rows: &[Value], is_pull| {
            rows.iter()
                .map(|row| {
                    crate::provider_issues::gitlab_relation(row, self.scope().instance(), is_pull)
                })
                .collect::<Result<Vec<_>>>()
        };
        let linked_issues = relations(&links.items, false)?;
        let linked_pull_requests = relations(&pulls.items, true)?;
        crate::provider_issues::attach_details(
            &mut issue,
            comments,
            linked_issues,
            linked_pull_requests,
            complete,
        );
        Ok(issue)
    }

    async fn issue_detail_rows(
        &self,
        issue_path: &[String],
        segment: &str,
        report: &RowsReport<'_>,
    ) -> Result<crate::provider_issues::IssueRows> {
        let mut path = borrow_path(issue_path);
        path.push(segment);
        crate::provider_issues::issue_rows_reporting(&self.client, &path, report).await
    }

    pub async fn change_request(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ChangeRequest> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?]);
        self.checked_change_request(
            &self.client.get(&borrow_path(&path)).await?,
            repository,
            number,
        )
    }

    pub async fn change_request_if_changed(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<ChangeRequest>> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?]);
        self.client
            .conditional_fetch(&borrow_path(&path), &[], validator)
            .await?
            .try_map(|value| self.checked_change_request(&value, repository, number))
    }

    fn checked_change_request(
        &self,
        value: &Value,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ChangeRequest> {
        let change = parse_change_request(value, self.scope().instance(), repository)?;
        if change.number != number {
            return Err(wire::rejected("merge request number"));
        }
        Ok(change)
    }

    pub async fn review_diff_version(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        expected_base: Option<&str>,
    ) -> Result<DiffVersion> {
        let expected_head = wire::commit_oid(expected_head, "expected_head")?;
        let value = self.verified_review_head(repository, number, &expected_head).await?;
        let refs = wire::object(&value, "diff_refs")?;
        let base_oid = wire::commit_oid(&wire::text(refs, "base_sha")?, "base_sha")?;
        let start_oid = wire::commit_oid(&wire::text(refs, "start_sha")?, "start_sha")?;
        if let Some(expected_base) = expected_base
            && base_oid != wire::commit_oid(expected_base, "expected_base")?
        {
            return Err(wire::rejected("review diff base changed"));
        }
        Ok(DiffVersion {
            head_oid: expected_head,
            base_oid: Some(base_oid),
            start_oid: Some(start_oid),
        })
    }

    pub async fn verified_review_head(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
    ) -> Result<Value> {
        let expected_head = wire::commit_oid(expected_head, "expected_head")?;
        let (value, tip) = self.merge_request_with_tip(repository, number).await?;
        if tip != expected_head {
            return Err(wire::review_head_changed());
        }
        let refs = wire::object(&value, "diff_refs")?;
        let refs_head = wire::commit_oid(&wire::text(refs, "head_sha")?, "head_sha")?;
        if refs_head != expected_head {
            return Err(Error::Validation { reason: GITLAB_DIFF_REFS_PENDING.to_owned() });
        }
        Ok(value)
    }

    pub async fn review_head_reading(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ReviewHeadReading> {
        let (value, tip) = self.merge_request_with_tip(repository, number).await?;
        let refs = wire::object(&value, "diff_refs")?;
        let diff_refs_head = wire::commit_oid(&wire::text(refs, "head_sha")?, "head_sha")?;
        Ok(ReviewHeadReading { tip, diff_refs_head })
    }

    async fn merge_request_with_tip(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<(Value, String)> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?]);
        let value = self.client.get(&borrow_path(&path)).await?;
        let change = parse_change_request(&value, self.scope().instance(), repository)?;
        if change.number != number {
            return Err(wire::rejected("merge request number"));
        }
        let tip = if change.from_fork {
            change.head_oid.clone()
        } else {
            self.source_branch_tip(&change).await?
        };
        Ok((value, tip))
    }

    async fn source_branch_tip(&self, change: &ChangeRequest) -> Result<String> {
        let project = change
            .source
            .repository_id
            .as_ref()
            .ok_or_else(|| wire::rejected("source_project_id"))?;
        let branch = wire::ref_name(&change.source.ref_name, "source_branch")?;
        let value = self
            .client
            .get(&["projects", project.as_str(), "repository", "branches", &branch])
            .await?;
        wire::commit_oid_field(wire::object(&value, "commit")?, "id")
    }

    pub async fn authenticated_user(&self) -> Result<AuthenticatedUser> {
        let (value, server_unix_seconds) = self.client.get_with_server_date(&["user"], &[]).await?;
        verify_account_value(&value, self.scope())?;
        Ok(AuthenticatedUser { username: wire::text(&value, "username")?, server_unix_seconds })
    }

    pub async fn authored_review_comments(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        username: &str,
    ) -> Result<Vec<ReviewComment>> {
        let mut authored = Vec::new();
        let mut cursor = PageCursor::First;
        let mut visited = std::collections::HashSet::new();
        for _ in 0..MAX_GITLAB_REVIEW_NOTE_PAGES {
            let page = self.discussions(repository, number, cursor).await?;
            for thread in page.items {
                authored.extend(
                    thread.comments.into_iter().filter(|comment| comment.author == username),
                );
            }
            match page.next {
                Some(next) if visited.insert(next.to_string()) => cursor = PageCursor::Next(next),
                Some(_) => return Err(wire::rejected("discussion pagination")),
                None => return Ok(authored),
            }
        }
        Err(wire::rejected("discussion page limit"))
    }

    pub async fn pending_draft_note_ids(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<Vec<u64>> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?, "draft_notes".into()]);
        self.all_pages(&borrow_path(&path))
            .await?
            .iter()
            .map(|note| wire::count(note, "id"))
            .collect()
    }

    pub(crate) async fn all_pages(&self, path: &[&str]) -> Result<Vec<Value>> {
        self.client
            .collect_pages(path, &page_query(), MAX_GITLAB_REVIEW_NOTE_PAGES, || {
                Error::Validation { reason: GITLAB_PAGE_LIMIT.to_owned() }
            })
            .await
    }

    async fn discard_created_draft_notes(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        created_ids: &[u64],
    ) -> Result<()> {
        for id in created_ids {
            let mut path = self.repository_path(repository)?;
            path.extend([
                "merge_requests".into(),
                positive_number(number)?,
                "draft_notes".into(),
                id.to_string(),
            ]);
            match self.client.delete(&borrow_path(&path)).await? {
                WriteOutcome::Confirmed(_) | WriteOutcome::ConfirmedWithFault { .. } => {}
                WriteOutcome::Uncertain { detail } => {
                    return Err(Error::Provider {
                        provider: self.scope().instance().kind().label().to_owned(),
                        detail,
                    });
                }
            }
        }
        Ok(())
    }

    pub async fn publish_review_notes(
        &self,
        app_data_dir: &Path,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        notes: Vec<GitlabDraftNote>,
    ) -> Result<WriteOutcome<()>> {
        if notes.is_empty() {
            return Err(Error::Validation { reason: GITLAB_NO_DRAFT_NOTES.to_owned() });
        }
        self.repository_path(repository)?;
        let key = (self.scope().clone(), repository.remote_id().clone(), number);
        let registry = REVIEW_LOCKS.get_or_init(|| tokio::sync::Mutex::new(HashMap::new()));
        let lock = {
            let mut locks = registry.lock().await;
            locks.retain(|_, lock| lock.strong_count() > 0);
            if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
                lock
            } else {
                let lock = Arc::new(tokio::sync::Mutex::new(()));
                locks.insert(key, Arc::downgrade(&lock));
                lock
            }
        };
        let _guard = lock.lock().await;
        let app_data_dir = app_data_dir.to_path_buf();
        let account = self.scope().id();
        let remote_id = repository.remote_id().as_str().to_owned();
        let _process_guard = tokio::task::spawn_blocking(move || {
            store::acquire_gitlab_review_lock(&app_data_dir, &account, &remote_id, number)
        })
        .await
        .map_err(|error| Error::Store {
            operation: GITLAB_REVIEW_LOCK_OPERATION,
            table: GITLAB_REVIEW_LOCK_SUBJECT.to_owned(),
            detail: error.to_string(),
        })??;
        let pending = self
            .pending_draft_note_ids(repository, number)
            .await
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
        if !pending.is_empty() {
            return Err(Error::Validation { reason: GITLAB_DRAFT_NOTES_PENDING.to_owned() });
        }
        let mut created_ids = Vec::new();
        let mut unattributed = false;
        match self
            .stage_and_publish(
                repository,
                number,
                expected_head,
                notes,
                &mut created_ids,
                &mut unattributed,
            )
            .await
        {
            Ok(outcome) => Ok(outcome),
            Err(source) => {
                let cleanup =
                    self.discard_created_draft_notes(repository, number, &created_ids).await;
                match (unattributed, cleanup) {
                    (false, Ok(())) => Err(source),
                    (true, Ok(())) => Err(Error::ReviewDraftCleanupIncomplete {
                        source: Box::new(source),
                        detail: GITLAB_DRAFT_ID_UNATTRIBUTED.to_owned(),
                    }),
                    (_, Err(cleanup)) => Err(Error::ReviewDraftCleanupIncomplete {
                        source: Box::new(source),
                        detail: format!("{GITLAB_DRAFT_CLEANUP_FAILED}: {cleanup}"),
                    }),
                }
            }
        }
    }

    async fn stage_and_publish(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        notes: Vec<GitlabDraftNote>,
        created_ids: &mut Vec<u64>,
        unattributed: &mut bool,
    ) -> Result<WriteOutcome<()>> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?, "draft_notes".into()]);
        for note in notes {
            let created = match self.client.post(&borrow_path(&path), note.payload).await {
                Ok(created) => created,
                Err(source) => {
                    *unattributed = true;
                    return Err(source);
                }
            };
            match created {
                WriteOutcome::Confirmed(value) | WriteOutcome::ConfirmedWithFault { value, .. } => {
                    match wire::count(&value, "id") {
                        Ok(id) => created_ids.push(id),
                        Err(source) => {
                            *unattributed = true;
                            return Err(source);
                        }
                    }
                }
                WriteOutcome::Uncertain { detail } => {
                    *unattributed = true;
                    return Err(Error::Provider {
                        provider: self.scope().instance().kind().label().to_owned(),
                        detail,
                    });
                }
            }
        }
        self.verified_review_head(repository, number, expected_head).await?;
        path.push("bulk_publish".into());
        let published = self.client.post_empty(&borrow_path(&path)).await?;
        match published {
            WriteOutcome::Confirmed(_) => Ok(WriteOutcome::Confirmed(())),
            WriteOutcome::ConfirmedWithFault { fault, .. } => {
                Ok(WriteOutcome::ConfirmedWithFault { value: (), fault })
            }
            WriteOutcome::Uncertain { detail } => Ok(WriteOutcome::Uncertain { detail }),
        }
    }

    async fn change_request_once(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ChangeRequest> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?]);
        let change = parse_change_request(
            &self.client.get_once(&borrow_path(&path)).await?,
            self.scope().instance(),
            repository,
        )?;
        if change.number != number {
            return Err(wire::rejected("merge request number"));
        }
        Ok(change)
    }
    pub async fn changed_files(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> Result<Page<ChangedFile>> {
        let (path, query) = self.changed_files_request(repository, number)?;
        map_page(self.client.page(&borrow_path(&path), &query, cursor).await?, parse_changed_file)
    }

    fn changed_files_request(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ChangedFilesRequest> {
        let mut path = self.repository_path(repository)?;
        let number = positive_number(number)?;
        path.extend(["merge_requests".into(), number.clone(), "diffs".into()]);
        let mut query = page_query();
        query.extend([
            ("id", repository.remote_id().as_str().to_owned()),
            ("merge_request_iid", number),
            ("unidiff", "false".to_owned()),
        ]);
        Ok((path, query))
    }
    pub async fn discussions(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> Result<Page<ReviewThread>> {
        let path = self.discussions_path(repository, number)?;
        map_page(self.client.page(&borrow_path(&path), &page_query(), cursor).await?, |value| {
            self.viewed_discussion(value)
        })
    }

    fn viewed_discussion(&self, value: &Value) -> Result<ReviewThread> {
        let mut thread = parse_discussion(value)?;
        let viewer = self.scope().account().as_str();
        for note in wire::list(value, "notes")? {
            let authored = match wire::optional_object(note, "author")? {
                Some(author) => wire::count(author, "id").is_ok_and(|id| id.to_string() == viewer),
                None => false,
            };
            if authored && !is_system_note(note) {
                thread.viewer_authored.push(wire::count(note, "id")?.to_string());
            }
        }
        Ok(thread)
    }

    pub async fn discussions_if_changed(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<Page<ReviewThread>>> {
        let path = self.discussions_path(repository, number)?;
        self.client
            .conditional_page(&borrow_path(&path), &page_query(), cursor, validator)
            .await?
            .try_map(|page| map_page(page, |value| self.viewed_discussion(value)))
    }

    pub async fn discussions_since(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
        since: Option<&Timestamp>,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<Page<ReviewThread>>> {
        if let Some(since) = since
            && cursor == PageCursor::First
        {
            let probe = self.newest_note_probe(repository, number).await?;
            if probe
                .newest_updated_at
                .as_ref()
                .is_none_or(|newest| newest.is_unchanged_since(since))
            {
                return Ok(ConditionalFetch::NotModified { server_at: Some(probe.server_at) });
            }
        }
        self.discussions_if_changed(repository, number, cursor, validator).await
    }

    async fn newest_note_probe(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<NewestNoteProbe> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?, "notes".into()]);
        let query = [
            (GITLAB_PER_PAGE_KEY, GITLAB_NEWEST_NOTE_ONLY.to_owned()),
            (GITLAB_ORDER_BY_KEY, GITLAB_UPDATED_AT_FIELD.to_owned()),
            (GITLAB_SORT_KEY, GITLAB_SORT_DESCENDING.to_owned()),
        ];
        let (value, server_at) =
            self.client.get_with_server_date(&borrow_path(&path), &query).await?;
        let server_at = server_at.ok_or_else(|| wire::rejected(GITLAB_SERVER_DATE_FIELD))?;
        let newest_updated_at = wire::root_list(&value, GITLAB_NOTES_PROBE_FIELD)?
            .first()
            .map(|note| Timestamp::from_field(note, GITLAB_UPDATED_AT_FIELD))
            .transpose()?;
        Ok(NewestNoteProbe { newest_updated_at, server_at })
    }

    fn discussions_path(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<Vec<String>> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?, "discussions".into()]);
        Ok(path)
    }
    pub async fn pipelines(
        &self,
        repository: &RepositoryIdentity,
        expected_head: &str,
        cursor: PageCursor,
    ) -> Result<Page<CheckRun>> {
        let expected_head = wire::commit_oid(expected_head, "expected_head")?;
        let mut path = self.repository_path(repository)?;
        path.push("pipelines".into());
        let mut query = page_query();
        query.push(("sha", expected_head.clone()));
        map_pipeline_page(
            self.client.page(&borrow_path(&path), &query, cursor).await?,
            &expected_head,
        )
    }
    pub async fn change_request_commit_oids(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> Result<Page<String>> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?, "commits".into()]);
        map_page(self.client.page(&borrow_path(&path), &page_query(), cursor).await?, |value| {
            wire::commit_oid_field(value, "id")
        })
    }
    pub async fn merge_request_pipelines(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        cursor: PageCursor,
    ) -> Result<GitlabPipelinePage> {
        let expected_head = wire::commit_oid(expected_head, "expected_head")?;
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?, "pipelines".into()]);
        let mut page = self.client.page(&borrow_path(&path), &page_query(), cursor).await?;
        let mut receiving = Vec::with_capacity(page.items.len());
        let mut uncounted = Vec::new();
        for pipeline in page.items {
            let project = RemoteRepositoryId::from_number(wire::count(&pipeline, "project_id")?);
            if project == *repository.remote_id() {
                receiving.push(pipeline);
            } else if wire::commit_oid_field(&pipeline, "sha")? == expected_head {
                uncounted.push(ProviderCheckDiagnostic {
                    run_id: wire::count(&pipeline, "id")?.to_string(),
                    message: FORK_PIPELINE_NOT_COUNTED.to_owned(),
                });
            }
        }
        page.items = receiving;
        let superseded = superseded_pipelines(&page.items)?;
        let page = map_pipeline_page(page, &expected_head)?;
        Ok(GitlabPipelinePage { page, uncounted, superseded })
    }

    pub async fn jobs(
        &self,
        repository: &RepositoryIdentity,
        pipeline: u64,
        expected_head: &str,
        cursor: PageCursor,
    ) -> Result<Page<CheckRun>> {
        self.jobs_with_history(repository, pipeline, expected_head, cursor, false).await
    }

    pub async fn job_attempts(
        &self,
        repository: &RepositoryIdentity,
        pipeline: u64,
        expected_head: &str,
        cursor: PageCursor,
    ) -> Result<Page<CheckRun>> {
        self.jobs_with_history(repository, pipeline, expected_head, cursor, true).await
    }

    async fn jobs_with_history(
        &self,
        repository: &RepositoryIdentity,
        pipeline: u64,
        expected_head: &str,
        cursor: PageCursor,
        retried: bool,
    ) -> Result<Page<CheckRun>> {
        let mut path = self.repository_path(repository)?;
        path.extend(["pipelines".into(), positive_number(pipeline)?, "jobs".into()]);
        let mut query = page_query();
        if retried {
            query.push(("include_retried", GITLAB_INCLUDE_RETRIED.to_owned()));
        }
        map_page(self.client.page(&borrow_path(&path), &query, cursor).await?, |value| {
            parse_job(value, expected_head)
        })
    }
    pub async fn deployed_preview(
        &self,
        repository: &RepositoryIdentity,
        head_oid: &str,
    ) -> Result<Option<DeployedPreview>> {
        let head = wire::commit_oid(head_oid, "head_oid")?;
        let mut path = self.repository_path(repository)?;
        path.push("deployments".into());
        let query = [
            ("status", DEPLOYMENT_SUCCEEDED.to_owned()),
            (ORDER_BY_PARAMETER, "created_at".to_owned()),
            ("sort", "desc".to_owned()),
            ("per_page", DEPLOYMENT_CANDIDATES.to_string()),
        ];
        let deployments = self.client.get_with_query(&borrow_path(&path), &query).await?;
        for deployment in wire::root_list(&deployments, "deployments")? {
            if wire::text(deployment, "sha")? != head {
                continue;
            }
            let environment = wire::object(deployment, "environment")?;
            let address = wire::optional_text(environment, "external_url")?;
            if let Some(preview) = address.as_deref().and_then(deployment::deployed_preview) {
                return Ok(Some(preview));
            }
        }
        Ok(None)
    }

    pub async fn commit_statuses_if_changed(
        &self,
        repository: &RepositoryIdentity,
        expected_head: &str,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<Page<CheckRun>>> {
        let mut path = self.repository_path(repository)?;
        path.extend([
            "repository".into(),
            "commits".into(),
            wire::commit_oid(expected_head, "expected_head")?,
            "statuses".into(),
        ]);
        self.client
            .conditional_page(&borrow_path(&path), &page_query(), PageCursor::First, validator)
            .await?
            .try_map(|page| map_page(page, |value| parse_commit_status(value, expected_head)))
    }

    pub async fn commit_statuses(
        &self,
        repository: &RepositoryIdentity,
        expected_head: &str,
        cursor: PageCursor,
    ) -> Result<Page<CheckRun>> {
        let mut path = self.repository_path(repository)?;
        path.extend([
            "repository".into(),
            "commits".into(),
            wire::commit_oid(expected_head, "expected_head")?,
            "statuses".into(),
        ]);
        map_page(self.client.page(&borrow_path(&path), &page_query(), cursor).await?, |value| {
            parse_commit_status(value, expected_head)
        })
    }

    pub async fn change_standing(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ChangeStanding> {
        let mut path = self.repository_path(repository)?;
        let project = self.client.get(&borrow_path(&path)).await?;
        path.extend(["merge_requests".into(), positive_number(number)?]);
        let current = self.client.get(&borrow_path(&path)).await?;
        let change = parse_change_request(&current, self.scope().instance(), repository)?;
        if change.number != number {
            return Err(wire::rejected("merge request number"));
        }
        let merge_methods = if may_merge(&current) && !flag_on(&project, GITLAB_TRAINS_FIELD)? {
            offered_merge_methods(&project, &current)?
        } else {
            Vec::new()
        };
        let reviewers = wire::list(&current, "reviewers")?
            .iter()
            .map(|reviewer| wire::text(reviewer, "username"))
            .collect::<Result<Vec<_>>>()?;
        Ok(ChangeStanding {
            change,
            labels: label_names(&current)?,
            reviewers,
            merge_methods: Some(merge_methods),
            auto_merge: wire::optional_flag(&current, GITLAB_SCHEDULED_FIELD)? == Some(true),
        })
    }

    pub async fn merge_options(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
    ) -> Result<ProviderMergeOptions> {
        if self.token_write_access().await? == TokenWriteAccess::ReadOnly {
            return Ok(ProviderMergeOptions {
                mode: ProviderMergeMode::Blocked,
                read_only: true,
                ..Default::default()
            });
        }
        let expected_head = wire::commit_oid(expected_head, "expected_head")?;
        let mut path = self.repository_path(repository)?;
        let project = self.client.get(&borrow_path(&path)).await?;
        path.extend(["merge_requests".into(), positive_number(number)?]);
        let current = self.client.get(&borrow_path(&path)).await?;
        if wire::commit_oid_field(&current, "sha")? != expected_head {
            return Err(wire::review_head_changed());
        }
        let methods = offered_merge_methods(&project, &current)?;
        let standing =
            if methods.is_empty() { ProviderMergeMode::Blocked } else { merge_mode(&current)? };
        let trains = flag_on(&project, GITLAB_TRAINS_FIELD)?;
        let past_train = trains && may_skip_train(&project)?;
        let admin_direct = past_train && standing == ProviderMergeMode::Direct;
        let mode = match standing {
            ProviderMergeMode::Direct | ProviderMergeMode::EnableAuto if trains => {
                ProviderMergeMode::Enqueue
            }
            other => other,
        };
        let fast_forward =
            project.get("merge_method").and_then(Value::as_str) == Some(GITLAB_FAST_FORWARD_METHOD);
        Ok(ProviderMergeOptions {
            mode,
            methods,
            fast_forward,
            admin_direct,
            past_train,
            read_only: false,
        })
    }

    pub async fn head_pipeline(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
    ) -> Result<Option<HeadPipeline>> {
        let project = self.repository_path(repository)?;
        let mut path = project.clone();
        path.extend(["merge_requests".into(), positive_number(number)?]);
        let current = self.client.get(&borrow_path(&path)).await?;
        if wire::commit_oid_field(&current, "sha")? != expected_head {
            return Err(wire::review_head_changed());
        }
        let Some(pipeline) = wire::optional_object(&current, "head_pipeline")? else {
            return Ok(None);
        };
        let owner = RemoteRepositoryId::from_number(wire::count(pipeline, "project_id")?);
        if &owner != repository.remote_id() {
            return Ok(None);
        }
        let sha = wire::commit_oid_field(pipeline, "sha")?;
        if sha != expected_head {
            let mut path = project;
            path.extend(["repository".into(), "commits".into(), sha.clone()]);
            let commit = self.client.get(&borrow_path(&path)).await?;
            let merges_head = wire::list(&commit, "parent_ids")?
                .iter()
                .any(|parent| parent.as_str() == Some(expected_head));
            if !merges_head || !ran_for_merge(pipeline, number)? {
                return Ok(None);
            }
        }
        Ok(Some(HeadPipeline {
            id: positive_id(wire::count(pipeline, "id")?, "head pipeline id")?,
            sha,
            passed: wire::text(pipeline, "status")? == "success",
        }))
    }

    pub async fn job_log(
        &self,
        repository: &RepositoryIdentity,
        job_id: &str,
        search_query: Option<&str>,
    ) -> Result<CapabilityOutcome<JobLog>> {
        let job_id = wire::positive_number_field(job_id, "job_id")?;
        let mut path = self.repository_path(repository)?;
        path.extend(["jobs".into(), job_id.clone(), "trace".into()]);
        match self.client.job_log(&borrow_path(&path), Capability::JobLogs).await? {
            CapabilityOutcome::Available(body) => {
                Ok(CapabilityOutcome::Available(JobLog::build(job_id, body, search_query)?))
            }
            CapabilityOutcome::Unavailable { capability, detail } => {
                Ok(CapabilityOutcome::Unavailable { capability, detail })
            }
        }
    }

    pub async fn approvals(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<CapabilityOutcome<ApprovalState>> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?, "approvals".into()]);
        match self.client.get_capability(&borrow_path(&path), Capability::Approvals).await? {
            CapabilityOutcome::Available(value) => {
                Ok(CapabilityOutcome::Available(parse_approvals(&value)?))
            }
            CapabilityOutcome::Unavailable { capability, detail } => {
                Ok(CapabilityOutcome::Unavailable { capability, detail })
            }
        }
    }
    pub async fn create_discussion(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        note: GitlabDraftNote,
    ) -> Result<WriteOutcome<String>> {
        let payload = json!({ "body": note.payload["note"], "position": note.payload["position"] });
        let path = self.merge_request_path(repository, number, &["discussions"])?;
        map_write(self.client.post(&borrow_path(&path), payload).await?, |value| {
            Ok(parse_discussion(value)?.id)
        })
    }

    pub async fn create_merge_request_note(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        body: &str,
    ) -> Result<WriteOutcome<String>> {
        let path = self.merge_request_path(repository, number, &["notes"])?;
        self.post_note(&path, body).await
    }

    pub async fn reply_to_discussion(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        discussion: &str,
        body: &str,
    ) -> Result<WriteOutcome<String>> {
        let discussion = discussion_id(discussion)?;
        let path =
            self.merge_request_path(repository, number, &["discussions", discussion, "notes"])?;
        self.post_note(&path, body).await
    }

    async fn post_note(&self, path: &[String], body: &str) -> Result<WriteOutcome<String>> {
        let payload = json!({ "body": note_body(body)? });
        map_write(self.client.post(&borrow_path(path), payload).await?, |value| {
            Ok(wire::count(value, "id")?.to_string())
        })
    }

    pub async fn set_discussion_resolved(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        discussion: &str,
        resolved: bool,
    ) -> Result<WriteOutcome<String>> {
        let id = discussion_id(discussion)?;
        let path = self.merge_request_path(repository, number, &["discussions", id])?;
        let payload = json!({ "resolved": resolved });
        map_write(self.client.put(&borrow_path(&path), payload).await?, |value| {
            let thread = parse_discussion(value)?;
            if thread.id == id && thread.resolved == resolved {
                Ok(thread.id)
            } else {
                Err(wire::rejected("discussion resolution"))
            }
        })
    }

    pub async fn edit_merge_request_note(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        note: &str,
        body: &str,
    ) -> Result<WriteOutcome<String>> {
        let note = note_id(note)?;
        let path = self.merge_request_path(repository, number, &["notes", &note])?;
        let payload = json!({ "body": note_body(body)? });
        map_write(self.client.put(&borrow_path(&path), payload).await?, |value| {
            if wire::count(value, "id")?.to_string() == note {
                Ok(note.clone())
            } else {
                Err(wire::rejected("note id"))
            }
        })
    }

    pub async fn delete_merge_request_note(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        note: &str,
    ) -> Result<WriteOutcome<String>> {
        let note = note_id(note)?;
        let path = self.merge_request_path(repository, number, &["notes", &note])?;
        map_write(self.client.delete(&borrow_path(&path)).await?, |_| Ok(note.clone()))
    }

    fn merge_request_path(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        tail: &[&str],
    ) -> Result<Vec<String>> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?]);
        path.extend(tail.iter().map(|segment| (*segment).to_owned()));
        Ok(path)
    }

    pub async fn approve(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
    ) -> Result<WriteOutcome<()>> {
        let expected_head = wire::commit_oid(expected_head, "expected_head")?;
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?, "approve".into()]);
        map_write(
            self.client.post(&borrow_path(&path), json!({"sha":expected_head})).await?,
            |value| parse_approval_confirmation(value, self.scope().account()),
        )
    }
    pub async fn retarget_target_branch(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        target_branch: &str,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let expected_head = pre_send(wire::commit_oid(expected_head, "expected_head"))?;
        let target_branch = pre_send(wire::ref_name(target_branch, "target_branch"))?;
        let current = pre_send(self.change_request(repository, number).await)?;
        if current.head_oid != expected_head {
            return Err(wire::review_head_changed().with_dispatch_phase(DispatchPhase::PreSend));
        }
        let mut path = pre_send(self.repository_path(repository))?;
        path.extend(["merge_requests".into(), pre_send(positive_number(number))?]);
        let outcome =
            self.client.put(&borrow_path(&path), json!({ "target_branch": target_branch })).await?;
        settle_retarget(
            outcome,
            self.change_request_once(repository, number),
            &expected_head,
            &target_branch,
            number,
            self.scope().instance().kind().label(),
        )
        .await
    }
    pub async fn create_change_request(
        &self,
        repository: &RepositoryIdentity,
        source_branch: &str,
        target_branch: &str,
        title: &str,
        description: &str,
        draft: bool,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        self.create_fork_change_request(
            repository,
            (repository, source_branch),
            target_branch,
            title,
            description,
            draft,
        )
        .await
    }

    pub async fn create_fork_change_request(
        &self,
        repository: &RepositoryIdentity,
        (source, source_branch): (&RepositoryIdentity, &str),
        target_branch: &str,
        title: &str,
        description: &str,
        draft: bool,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let request = pre_send(wire::OutgoingChangeRequest::new(
            source_branch,
            target_branch,
            title,
            description,
            "description",
        ))?;
        pre_send(refuse_quick_action(&request.body))?;
        let title = pre_send(draft_title(request.title, draft))?;
        let mut path = pre_send(self.repository_path(source))?;
        path.push("merge_requests".into());
        let mut payload = json!({"source_branch": request.source_branch, "target_branch": request.target_branch, "title": title, "description": request.body});
        if source.remote_id() != repository.remote_id() {
            payload["target_project_id"] = json!(repository.remote_id().as_str());
        }
        let outcome = self.client.post(&borrow_path(&path), payload).await?;
        map_write(outcome, |value| parse_change_request(value, self.scope().instance(), repository))
    }

    pub async fn repository_labels(&self, repository: &RepositoryIdentity) -> Result<Vec<String>> {
        let mut path = self.repository_path(repository)?;
        path.push("labels".into());
        let rows = crate::provider_issues::issue_rows(&self.client, &borrow_path(&path)).await?;
        rows.items.iter().map(|label| wire::text(label, "name")).collect()
    }
    pub async fn pull_request_action(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        action: &ProviderPullRequestAction,
    ) -> Result<WriteOutcome<()>> {
        let PreparedAction { path, request, confirm } = pre_send(
            self.prepare_pull_request_action(repository, number, expected_head, action).await,
        )?;
        let segments = borrow_path(&path);
        let outcome = match request {
            ActionRequest::Put(payload) => self.client.put(&segments, payload).await?,
            ActionRequest::Post(payload) => self.client.post(&segments, payload).await?,
            ActionRequest::PostEmpty => self.client.post_empty(&segments).await?,
        };
        if matches!(action, ProviderPullRequestAction::DisableAutoMerge)
            && let WriteOutcome::Confirmed(reply)
            | WriteOutcome::ConfirmedWithFault { value: reply, .. } = &outcome
            && reply.get("status").and_then(Value::as_str) != Some("success")
        {
            return Err(wire::invalid(GITLAB_CANCEL_REFUSED));
        }
        if matches!(action, ProviderPullRequestAction::Enqueue) {
            let entered = self.on_merge_train(repository, number).await;
            return map_write(outcome, |_| entered);
        }
        map_write(outcome, confirm)
    }

    async fn on_merge_train(&self, repository: &RepositoryIdentity, number: u64) -> Result<()> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?]);
        let current = self.client.get(&borrow_path(&path)).await?;
        if wire::optional_flag(&current, GITLAB_SCHEDULED_FIELD)? == Some(true) {
            return Ok(());
        }
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_trains".into(), "merge_requests".into(), positive_number(number)?]);
        let car = self.client.get(&borrow_path(&path)).await?;
        let entered = car.get("merge_request").and_then(|request| request.get("iid"));
        if entered.and_then(Value::as_u64) == Some(number) {
            Ok(())
        } else {
            Err(wire::rejected("merge train"))
        }
    }

    async fn prepare_pull_request_action(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        action: &ProviderPullRequestAction,
    ) -> Result<PreparedAction> {
        if matches!(action, ProviderPullRequestAction::Dequeue) {
            return Err(wire::invalid(GITLAB_TRAIN_DEQUEUE));
        }
        if matches!(
            action,
            ProviderPullRequestAction::Merge { method: ProviderMergeMethod::Rebase }
                | ProviderPullRequestAction::EnableAutoMerge {
                    method: Some(ProviderMergeMethod::Rebase)
                }
        ) {
            return Err(Error::Validation { reason: GITLAB_REBASE_MERGE_UNSUPPORTED.to_owned() });
        }
        let expected_head = wire::commit_oid(expected_head, "expected_head")?;
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), positive_number(number)?]);
        let current = self.client.get(&borrow_path(&path)).await?;
        let change = parse_change_request(&current, self.scope().instance(), repository)?;
        if change.number != number {
            return Err(wire::rejected("merge request number"));
        }
        if change.head_oid != expected_head {
            return Err(wire::review_head_changed());
        }
        match action {
            ProviderPullRequestAction::Merge { method } => {
                if *method == ProviderMergeMethod::Merge && squashes(&current)? {
                    return Err(wire::invalid(GITLAB_SQUASH_SET));
                }
                let project_path = self.repository_path(repository)?;
                let project = self.client.get(&borrow_path(&project_path)).await?;
                let trains = flag_on(&project, GITLAB_TRAINS_FIELD)?;
                if trains && !may_skip_train(&project)? {
                    return Err(wire::invalid(GITLAB_TRAIN_REQUIRED));
                }
                path.push(GITLAB_MERGE_SEGMENT.into());
                let mut payload = json!({
                    "sha": expected_head,
                    "squash": *method == ProviderMergeMethod::Squash,
                });
                if trains {
                    payload["skip_merge_train"] = json!(true);
                }
                Ok(put_action(path, payload, state_confirmation(GITLAB_STATE_MERGED)))
            }
            ProviderPullRequestAction::Close => Ok(put_action(
                path,
                json!({ "state_event": GITLAB_STATE_EVENT_CLOSE }),
                state_confirmation(GITLAB_STATE_CLOSED),
            )),
            ProviderPullRequestAction::Reopen => Ok(put_action(
                path,
                json!({ "state_event": GITLAB_STATE_EVENT_REOPEN }),
                state_confirmation(GITLAB_STATE_OPENED),
            )),
            ProviderPullRequestAction::MarkReady => mark_ready_action(path, &current),
            ProviderPullRequestAction::ConvertToDraft => convert_to_draft_action(path, &current),
            ProviderPullRequestAction::RerunFailedChecks => {
                self.rerun_checks_action(repository, &current, &expected_head)
            }
            ProviderPullRequestAction::RerunJob { job_id } => {
                self.rerun_job_action(repository, &current, job_id, &expected_head).await
            }
            ProviderPullRequestAction::RequestReviewers { reviewers } => {
                self.request_reviewers_action(path, &current, reviewers).await
            }
            ProviderPullRequestAction::RemoveReviewers { reviewers } => {
                self.remove_reviewers_action(path, &current, reviewers).await
            }
            ProviderPullRequestAction::SetLabels { labels } => set_labels_action(path, labels),
            ProviderPullRequestAction::SetText { title, body } => {
                set_text_action(path, &current, title, body)
            }
            ProviderPullRequestAction::EnableAutoMerge { method } => {
                if !runs_pipeline(&current)? {
                    return Err(wire::invalid(GITLAB_NOTHING_RUNNING));
                }
                if *method == Some(ProviderMergeMethod::Merge) && squashes(&current)? {
                    return Err(wire::invalid(GITLAB_SQUASH_SET));
                }
                path.push(GITLAB_MERGE_SEGMENT.into());
                let mut payload = json!({
                    "sha": expected_head,
                    "auto_merge": true,
                    GITLAB_SCHEDULED_FIELD: true,
                });
                if let Some(method) = method {
                    payload["squash"] = json!(*method == ProviderMergeMethod::Squash);
                }
                Ok(put_action(path, payload, |value| {
                    if wire::optional_flag(value, GITLAB_SCHEDULED_FIELD)? == Some(true) {
                        Ok(())
                    } else if wire::text(value, "state")? == GITLAB_STATE_MERGED {
                        Err(wire::invalid(GITLAB_MERGED_AT_ONCE))
                    } else {
                        Err(wire::rejected(GITLAB_SCHEDULED_FIELD))
                    }
                }))
            }
            ProviderPullRequestAction::DisableAutoMerge => {
                if wire::optional_flag(&current, GITLAB_SCHEDULED_FIELD)? != Some(true)
                    || wire::text(&current, "state")? != GITLAB_QUERY_STATE_OPENED
                {
                    return Err(wire::invalid(GITLAB_NOT_SCHEDULED));
                }
                path.push(GITLAB_CANCEL_AUTO_MERGE_SEGMENT.into());
                Ok(PreparedAction {
                    path,
                    request: ActionRequest::PostEmpty,
                    confirm: Box::new(|_| Ok(())),
                })
            }
            ProviderPullRequestAction::Enqueue => {
                let mut train = self.repository_path(repository)?;
                train.extend([
                    "merge_trains".into(),
                    "merge_requests".into(),
                    positive_number(number)?,
                ]);
                let mut payload = json!({
                    "sha": expected_head,
                    "auto_merge": runs_pipeline(&current)?,
                });
                if squashes(&current)? {
                    payload["squash"] = json!(true);
                }
                Ok(PreparedAction {
                    path: train,
                    request: ActionRequest::Post(payload),
                    confirm: Box::new(|_| Ok(())),
                })
            }
            ProviderPullRequestAction::Dequeue => Err(wire::invalid(GITLAB_TRAIN_DEQUEUE)),
        }
    }

    pub(crate) fn pipeline_path(
        &self,
        repository: &RepositoryIdentity,
        id: String,
        verb: &str,
    ) -> Result<Vec<String>> {
        let mut path = self.repository_path(repository)?;
        path.extend([GITLAB_PIPELINES_SEGMENT.into(), id, verb.into()]);
        Ok(path)
    }

    fn rerun_checks_action(
        &self,
        repository: &RepositoryIdentity,
        current: &Value,
        expected_head: &str,
    ) -> Result<PreparedAction> {
        let id = head_pipeline_id(current, expected_head)?;
        let path = self.pipeline_path(repository, id.to_string(), GITLAB_RETRY_SEGMENT)?;
        Ok(PreparedAction {
            path,
            request: ActionRequest::PostEmpty,
            confirm: Box::new(move |value| {
                if wire::count(value, "id")? == id {
                    Ok(())
                } else {
                    Err(wire::rejected("pipeline id"))
                }
            }),
        })
    }

    async fn rerun_job_action(
        &self,
        repository: &RepositoryIdentity,
        current: &Value,
        job_id: &str,
        expected_head: &str,
    ) -> Result<PreparedAction> {
        let job_id = wire::positive_number_field(job_id, "job_id")?;
        let pipeline_id = head_pipeline_id(current, expected_head)?;
        let mut path = self.repository_path(repository)?;
        path.extend([GITLAB_JOBS_SEGMENT.into(), job_id]);
        let job = self.client.get(&borrow_path(&path)).await?;
        if job_pipeline_id(&job)? != pipeline_id {
            return Err(wire::rejected("job pipeline"));
        }
        path.push(GITLAB_RETRY_SEGMENT.into());
        Ok(PreparedAction {
            path,
            request: ActionRequest::PostEmpty,
            confirm: Box::new(move |value| {
                if job_pipeline_id(value)? == pipeline_id {
                    Ok(())
                } else {
                    Err(wire::rejected("job pipeline"))
                }
            }),
        })
    }

    async fn request_reviewers_action(
        &self,
        path: Vec<String>,
        current: &Value,
        reviewers: &[String],
    ) -> Result<PreparedAction> {
        if reviewers.is_empty() || reviewers.len() > MAX_GITLAB_ACTION_REVIEWERS {
            return Err(Error::Validation { reason: GITLAB_REVIEWERS_INVALID.to_owned() });
        }
        let mut ids = reviewer_ids(current)?;
        for username in reviewers {
            let id = self.resolve_reviewer_id(username).await?;
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids.len() > MAX_GITLAB_ACTION_REVIEWERS {
            return Err(Error::Validation { reason: GITLAB_REVIEWERS_INVALID.to_owned() });
        }
        let requested = ids.clone();
        Ok(put_action(path, json!({ "reviewer_ids": ids }), move |value| {
            let assigned = reviewer_ids(value)?;
            if requested.iter().all(|id| assigned.contains(id)) {
                Ok(())
            } else {
                Err(wire::rejected("reviewers"))
            }
        }))
    }

    async fn remove_reviewers_action(
        &self,
        path: Vec<String>,
        current: &Value,
        reviewers: &[String],
    ) -> Result<PreparedAction> {
        if reviewers.is_empty() || reviewers.len() > MAX_GITLAB_ACTION_REVIEWERS {
            return Err(Error::Validation { reason: GITLAB_REVIEWERS_INVALID.to_owned() });
        }
        let assigned_now = wire::list(current, "reviewers")?
            .iter()
            .map(|reviewer| {
                Ok((
                    wire::text(reviewer, "username")?,
                    positive_id(wire::count(reviewer, "id")?, "reviewer id")?,
                ))
            })
            .collect::<Result<Vec<(String, u64)>>>()?;
        let mut removed = Vec::with_capacity(reviewers.len());
        for username in reviewers {
            let (_, id) = assigned_now
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(username))
                .ok_or_else(|| Error::Validation {
                    reason: GITLAB_REVIEWER_UNRESOLVED.to_owned(),
                })?;
            removed.push(*id);
        }
        let remaining: Vec<u64> =
            reviewer_ids(current)?.into_iter().filter(|id| !removed.contains(id)).collect();
        Ok(put_action(path, json!({ "reviewer_ids": remaining }), move |value| {
            let assigned = reviewer_ids(value)?;
            if removed.iter().all(|id| !assigned.contains(id)) {
                Ok(())
            } else {
                Err(wire::rejected("reviewers"))
            }
        }))
    }

    pub async fn assignable_reviewers(
        &self,
        repository: &RepositoryIdentity,
        query: &str,
    ) -> Result<Vec<ProviderReviewerCandidate>> {
        let mut path = self.repository_path(repository)?;
        path.extend([GITLAB_MEMBERS_SEGMENT.into(), GITLAB_ALL_SEGMENT.into()]);
        let found = self
            .client
            .get_with_query(
                &borrow_path(&path),
                &[
                    (GITLAB_MEMBER_QUERY_KEY, wire::bounded_text(query, "reviewer query")?),
                    (GITLAB_PER_PAGE_KEY, REVIEWER_CANDIDATE_LIMIT.to_string()),
                ],
            )
            .await?;
        wire::root_list(&found, "members")?
            .iter()
            .map(|member| {
                Ok(ProviderReviewerCandidate {
                    login: wire::text(member, "username")?,
                    name: wire::optional_text(member, "name")?,
                })
            })
            .collect()
    }

    async fn resolve_reviewer_id(&self, username: &str) -> Result<u64> {
        if username.is_empty()
            || username.len() > MAX_GITLAB_USERNAME_BYTES
            || !username
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || GITLAB_USERNAME_EXTRA_CHARS.contains(&c))
        {
            return Err(Error::Validation { reason: GITLAB_REVIEWER_UNRESOLVED.to_owned() });
        }
        let found = self
            .client
            .get_with_query(
                &[GITLAB_USERS_SEGMENT],
                &[(GITLAB_USERNAME_QUERY_KEY, username.to_owned())],
            )
            .await?;
        let [user] = wire::root_list(&found, "users")?.as_slice() else {
            return Err(Error::Validation { reason: GITLAB_REVIEWER_UNRESOLVED.to_owned() });
        };
        if !wire::text(user, "username")?.eq_ignore_ascii_case(username) {
            return Err(wire::rejected("reviewer username"));
        }
        positive_id(wire::count(user, "id")?, "reviewer id")
    }
}

enum ActionRequest {
    Put(Value),
    Post(Value),
    PostEmpty,
}

type ActionConfirmation = Box<dyn FnOnce(&Value) -> Result<()> + Send>;

struct PreparedAction {
    path: Vec<String>,
    request: ActionRequest,
    confirm: ActionConfirmation,
}

fn offered_merge_methods(project: &Value, current: &Value) -> Result<Vec<ProviderMergeMethod>> {
    use ProviderMergeMethod::{Merge, Squash};
    let methods = match project.get("squash_option").and_then(Value::as_str) {
        Some("never") => vec![Merge],
        Some("always") => vec![Squash],
        Some("default_on" | "default_off") | None => vec![Merge, Squash],
        Some(_) => Vec::new(),
    };
    Ok(if methods.contains(&Squash) && squashes(current)? { vec![Squash] } else { methods })
}

fn may_skip_train(project: &Value) -> Result<bool> {
    let enforcement = project.get(GITLAB_TRAIN_ENFORCEMENT_FIELD).and_then(Value::as_str);
    if !flag_on(project, GITLAB_TRAIN_SKIP_FIELD)? {
        return Ok(false);
    }
    Ok(match enforcement {
        Some(GITLAB_TRAIN_ENFORCED_FOR_ALL) => false,
        Some(GITLAB_TRAIN_OWNERS_ONLY) => {
            access_level(project)?.is_some_and(|level| level >= OWNER_ACCESS)
        }
        _ => true,
    })
}

fn access_level(project: &Value) -> Result<Option<u64>> {
    let Some(permissions) = wire::optional_object(project, "permissions")? else {
        return Ok(None);
    };
    let level = |field: &'static str| -> Result<Option<u64>> {
        wire::optional_object(permissions, field)?
            .map(|value| wire::count(value, "access_level"))
            .transpose()
    };
    Ok(level("project_access")?.into_iter().chain(level("group_access")?).max())
}

fn flag_on(value: &Value, field: &str) -> Result<bool> {
    Ok(wire::optional_flag(value, field)? == Some(true))
}

fn squashes(current: &Value) -> Result<bool> {
    let outcome = wire::optional_flag(current, "squash_on_merge")?;
    Ok(outcome.or(wire::optional_flag(current, "squash")?) == Some(true))
}

fn may_merge(current: &Value) -> bool {
    current.get("user").and_then(|user| user.get("can_merge")) != Some(&Value::Bool(false))
}

fn runs_pipeline(current: &Value) -> Result<bool> {
    Ok(wire::optional_object(current, "head_pipeline")?
        .and_then(|pipeline| pipeline.get("status"))
        .and_then(Value::as_str)
        .is_some_and(|status| GITLAB_ACTIVE_PIPELINE.contains(&status)))
}

fn merge_mode(current: &Value) -> Result<ProviderMergeMode> {
    if wire::text(current, "state")? != GITLAB_QUERY_STATE_OPENED || !may_merge(current) {
        return Ok(ProviderMergeMode::Blocked);
    }
    if flag_on(current, GITLAB_SCHEDULED_FIELD)? {
        return Ok(ProviderMergeMode::DisableAuto);
    }
    let running = runs_pipeline(current)?;
    let standing = current
        .get("detailed_merge_status")
        .or_else(|| current.get("merge_status"))
        .and_then(Value::as_str);
    Ok(match standing {
        Some("mergeable" | "can_be_merged") if !running => ProviderMergeMode::Direct,
        Some("mergeable" | "can_be_merged" | "ci_still_running" | "ci_must_pass") if running => {
            ProviderMergeMode::EnableAuto
        }
        _ => ProviderMergeMode::Blocked,
    })
}

fn put_action(
    path: Vec<String>,
    payload: Value,
    confirm: impl FnOnce(&Value) -> Result<()> + Send + 'static,
) -> PreparedAction {
    PreparedAction { path, request: ActionRequest::Put(payload), confirm: Box::new(confirm) }
}

fn state_confirmation(expected: &'static str) -> impl FnOnce(&Value) -> Result<()> + Send {
    move |value| {
        if wire::text(value, "state")? == expected {
            Ok(())
        } else {
            Err(wire::rejected("merge request state"))
        }
    }
}

fn head_pipeline_id(current: &Value, expected_head: &str) -> Result<u64> {
    let pipeline = wire::optional_object(current, "head_pipeline")?
        .ok_or_else(|| Error::Validation { reason: GITLAB_NO_HEAD_PIPELINE.to_owned() })?;
    let id = positive_id(wire::count(pipeline, "id")?, "head pipeline id")?;
    if wire::commit_oid_field(pipeline, "sha")? != expected_head {
        return Err(wire::rejected("pipeline SHA"));
    }
    Ok(id)
}

fn job_pipeline_id(job: &Value) -> Result<u64> {
    positive_id(wire::count(wire::object(job, "pipeline")?, "id")?, "job pipeline id")
}

fn positive_id(id: u64, field: &str) -> Result<u64> {
    if id == 0 {
        return Err(wire::rejected(field));
    }
    Ok(id)
}

fn reviewer_ids(value: &Value) -> Result<Vec<u64>> {
    wire::list(value, "reviewers")?
        .iter()
        .map(|reviewer| positive_id(wire::count(reviewer, "id")?, "reviewer id"))
        .collect()
}

fn strip_draft_marker(title: &str) -> Option<&str> {
    let lowered = title.to_ascii_lowercase();
    GITLAB_DRAFT_MARKERS
        .iter()
        .find(|marker| lowered.starts_with(**marker))
        .and_then(|marker| title.get(marker.len()..))
        .map(str::trim_start)
        .filter(|stripped| !stripped.is_empty())
}

fn draft_title(title: String, draft: bool) -> Result<String> {
    let lowered = title.trim_start().to_ascii_lowercase();
    match (GITLAB_DRAFT_MARKERS.iter().any(|marker| lowered.starts_with(marker)), draft) {
        (false, true) => Ok(format!("{GITLAB_DRAFT_PREFIX}{title}")),
        (true, false) => Err(Error::Validation { reason: GITLAB_TITLE_MARKS_DRAFT.to_owned() }),
        (true, true) | (false, false) => Ok(title),
    }
}

fn refuse_quick_action(text: &str) -> Result<()> {
    if holds_quick_action(text) {
        return Err(Error::Validation { reason: GITLAB_QUICK_ACTION_REFUSED.to_owned() });
    }
    Ok(())
}

pub fn holds_quick_action(text: &str) -> bool {
    let (mut fenced, mut hidden) = (false, false);
    for line in text.lines() {
        if line.starts_with(CODE_FENCE) {
            (fenced, hidden) = (!fenced, false);
        } else if is_quick_action_line(line) {
            if !fenced {
                return true;
            }
            hidden = true;
        }
    }
    hidden
}

pub fn is_quick_action_line(line: &str) -> bool {
    let mut characters = line.chars();
    characters.next() == Some(QUICK_ACTION_PREFIX)
        && characters.next().is_some_and(|character| character.is_ascii_alphabetic())
}

fn mark_ready_action(path: Vec<String>, current: &Value) -> Result<PreparedAction> {
    if !wire::flag(current, "draft")? {
        return Err(Error::Validation { reason: GITLAB_NOT_A_DRAFT.to_owned() });
    }
    let title = wire::text(current, "title")?;
    let stripped = strip_draft_marker(&title)
        .ok_or_else(|| Error::Validation { reason: GITLAB_DRAFT_MARKER_UNSUPPORTED.to_owned() })?;
    Ok(put_action(path, json!({ "title": stripped }), |value| {
        if wire::flag(value, "draft")? { Err(wire::rejected("draft")) } else { Ok(()) }
    }))
}

fn convert_to_draft_action(path: Vec<String>, current: &Value) -> Result<PreparedAction> {
    if wire::flag(current, "draft")? {
        return Err(Error::Validation { reason: GITLAB_ALREADY_A_DRAFT.to_owned() });
    }
    let title = wire::text(current, "title")?;
    Ok(put_action(path, json!({ "title": format!("{GITLAB_DRAFT_PREFIX}{title}") }), |value| {
        if wire::flag(value, "draft")? { Ok(()) } else { Err(wire::rejected("draft")) }
    }))
}

fn set_text_action(
    path: Vec<String>,
    current: &Value,
    title: &str,
    body: &str,
) -> Result<PreparedAction> {
    let title = wire::bounded_text(title, "title")?;
    let title = draft_title(title, wire::flag(current, "draft")?)?;
    let description = validate_outgoing_description(body)?;
    let saved = wire::optional_raw(current, "description")?.map(|text| text.replace("\r\n", "\n"));
    if saved != Some(body.replace("\r\n", "\n")) {
        refuse_quick_action(&description)?;
    }
    let payload = json!({ "title": title, "description": description });
    Ok(put_action(path, payload, move |value| confirm_title(value, &title)))
}

fn label_names(value: &Value) -> Result<Vec<String>> {
    wire::list(value, "labels")?
        .iter()
        .map(|label| label.as_str().map(str::to_owned).ok_or_else(|| wire::rejected("labels")))
        .collect()
}

fn set_labels_action(path: Vec<String>, labels: &[String]) -> Result<PreparedAction> {
    if labels.len() > MAX_GITLAB_ACTION_LABELS {
        return Err(Error::Validation { reason: GITLAB_LABELS_EXCEED_LIMIT.to_owned() });
    }
    let mut names = labels
        .iter()
        .map(|label| {
            if label.len() > MAX_GITLAB_LABEL_BYTES || label.contains(GITLAB_LABEL_SEPARATOR) {
                return Err(Error::Validation { reason: GITLAB_LABEL_INVALID.to_owned() });
            }
            wire::bounded_text(label, "label")
        })
        .collect::<Result<Vec<_>>>()?;
    names.sort_unstable();
    names.dedup();
    let payload = json!({ "labels": names.join(GITLAB_LABEL_SEPARATOR) });
    Ok(put_action(path, payload, move |value| {
        let mut assigned = label_names(value)?;
        assigned.sort_unstable();
        if assigned == names { Ok(()) } else { Err(wire::rejected("labels")) }
    }))
}

pub fn parse_forge_repository(
    value: &Value,
    instance: &ProviderInstance,
) -> Result<ForgeRepositorySummary> {
    let visibility = match wire::text(value, "visibility")?.as_str() {
        PUBLIC_VISIBILITY => ForgeVisibility::Public,
        PRIVATE_VISIBILITY => ForgeVisibility::Private,
        INTERNAL_VISIBILITY => ForgeVisibility::Internal,
        _ => return Err(wire::rejected("visibility")),
    };
    Ok(ForgeRepositorySummary {
        summary: parse_repository(value, instance)?,
        visibility,
        stars: wire::count(value, "star_count")?,
        pushed_at: Timestamp::optional_from_field(value, "last_activity_at")?
            .map(|timestamp| timestamp.as_str().to_owned()),
    })
}

pub fn parse_repository(value: &Value, instance: &ProviderInstance) -> Result<RepositorySummary> {
    let full_path = wire::text(value, "path_with_namespace")?;
    let locator = RepositoryLocator::parse(&full_path)?;
    let path: Vec<&str> =
        locator.namespace().iter().map(String::as_str).chain([locator.name()]).collect();
    let upstream = wire::optional_object(value, "forked_from_project")?;
    let upstream_full_path =
        upstream.map(|project| wire::text(project, "path_with_namespace")).transpose()?;
    if let Some(path) = &upstream_full_path {
        RepositoryLocator::parse(path)?;
    }
    let level = access_level(value)?;
    let permissions = RepositoryPermissions {
        read: level.is_some_and(|level| level >= GUEST_ACCESS),
        write: level.is_some_and(|level| level >= DEVELOPER_ACCESS),
        review: level.is_some_and(|level| level >= REPORTER_ACCESS),
        administer: level.is_some_and(|level| level >= MAINTAINER_ACCESS),
    };
    Ok(RepositorySummary {
        remote_id: RemoteRepositoryId::from_number(wire::count(value, "id")?),
        full_path,
        default_branch: wire::optional_text(value, "default_branch")?,
        is_fork: upstream.is_some(),
        upstream: upstream
            .map(|value| wire::count(value, "id").map(RemoteRepositoryId::from_number))
            .transpose()?,
        upstream_full_path,
        permissions,
        web_url: web_url_within(
            &wire::text(value, "web_url")?,
            instance.web_origin(),
            "web_url",
            &path,
        )?,
    })
}

pub fn parse_change_request(
    value: &Value,
    instance: &ProviderInstance,
    repository: &RepositoryIdentity,
) -> Result<ChangeRequest> {
    if repository.scope().instance() != instance {
        return Err(wire::rejected("merge request repository scope"));
    }
    let target_id = RemoteRepositoryId::from_number(wire::count(value, "target_project_id")?);
    if &target_id != repository.remote_id() {
        return Err(wire::rejected("merge request target project"));
    }
    let number = wire::count(value, "iid")?;
    let number_path = number.to_string();
    let path: Vec<&str> = repository
        .locator()
        .namespace()
        .iter()
        .map(String::as_str)
        .chain([
            repository.locator().name(),
            GITLAB_MERGE_WEB_ROOT,
            GITLAB_MERGE_WEB_SEGMENT,
            &number_path,
        ])
        .collect();
    let source_id =
        wire::optional_count(value, "source_project_id")?.map(RemoteRepositoryId::from_number);
    let head_oid = wire::commit_oid_field(value, "sha")?;
    let diff = wire::optional_object(value, "diff_refs")?;
    let base_oid =
        diff.map(|value| wire::optional_commit_oid(value, "base_sha")).transpose()?.flatten();
    let state = match wire::text(value, "state")?.as_str() {
        "opened" => ChangeRequestState::Open,
        "merged" => ChangeRequestState::Merged,
        "closed" => ChangeRequestState::Closed,
        "locked" => ChangeRequestState::Locked,
        _ => return Err(wire::rejected("state")),
    };
    Ok(ChangeRequest {
        display: parse_people(value, "author", "reviewers", "username")?,
        id: wire::count(value, "id")?.to_string(),
        number,
        title: wire::text(value, "title")?,
        body: wire::prose(value, "description")?,
        state,
        draft: wire::optional_flag(value, "draft")? == Some(true)
            || wire::optional_flag(value, "work_in_progress")? == Some(true),
        author: author_or_ghost(value)?,
        from_fork: source_id.as_ref() != Some(&target_id),
        maintainers_can_edit: wire::optional_flag(value, "allow_collaboration")?,
        source: BranchAnchor {
            repository_id: source_id,
            full_path: None,
            ref_name: wire::ref_name_field(value, "source_branch")?,
            commit_oid: Some(head_oid.clone()),
        },
        target: BranchAnchor {
            repository_id: Some(target_id),
            full_path: None,
            ref_name: wire::ref_name_field(value, "target_branch")?,
            commit_oid: None,
        },
        head_oid,
        base_oid,
        changed_files: parse_changes_count(value)?,
        commit_count: None,
        web_url: web_url_within(
            &wire::text(value, "web_url")?,
            instance.web_origin(),
            "web_url",
            &path,
        )?,
        created_at: Timestamp::from_field(value, "created_at")?,
        updated_at: Timestamp::from_field(value, GITLAB_UPDATED_AT_FIELD)?,
        native_stack: None,
    })
}

pub(crate) fn parse_changes_count(value: &Value) -> Result<Option<u64>> {
    let Some(raw) = wire::optional_text(value, "changes_count")? else {
        return Ok(None);
    };
    match raw.parse::<u64>() {
        Ok(count) => Ok(Some(count)),
        Err(_) if raw == GITLAB_CAPPED_CHANGES_COUNT => Ok(None),
        Err(_) => Err(wire::rejected("changes_count")),
    }
}

pub fn parse_changed_file(value: &Value) -> Result<ChangedFile> {
    let kind = if wire::flag(value, "deleted_file")? {
        FileChangeKind::Removed
    } else if wire::flag(value, "renamed_file")? {
        FileChangeKind::Renamed
    } else if wire::flag(value, "new_file")? {
        FileChangeKind::Added
    } else {
        FileChangeKind::Modified
    };
    let supplied_patch = wire::optional_patch(value, "diff")?;
    let binary = supplied_patch.as_deref().is_some_and(is_binary_diff);
    let patch_gap = if wire::optional_flag(value, "too_large")? == Some(true) {
        Some(ProviderPatchGap::TooLarge)
    } else if wire::optional_flag(value, "collapsed")? == Some(true) {
        Some(ProviderPatchGap::Collapsed)
    } else {
        None
    };
    let withheld = binary || patch_gap.is_some();
    let patch = if withheld { None } else { supplied_patch.clone() };
    let additions = patch.as_deref().map(|patch| count_hunk_lines(patch, '+'));
    let deletions = patch.as_deref().map(|patch| count_hunk_lines(patch, '-'));
    let previous_path = match kind {
        FileChangeKind::Added => None,
        _ => Some(wire::repository_relative_path_field(value, "old_path")?),
    };
    let mode_change =
        match (wire::optional_text(value, "a_mode")?, wire::optional_text(value, "b_mode")?) {
            (Some(old), Some(new))
                if old != new
                    && !matches!(kind, FileChangeKind::Added | FileChangeKind::Removed) =>
            {
                Some(ProviderModeChange {
                    old: wire::file_mode(&old, "a_mode")?,
                    new: wire::file_mode(&new, "b_mode")?,
                })
            }
            _ => None,
        };
    Ok(ChangedFile {
        path: wire::repository_relative_path_field(value, "new_path")?,
        previous_path,
        mode_change,
        kind,
        additions,
        deletions,
        binary: binary.then_some(true),
        patch,
        supplied_patch,
        blob_oid: None,
        patch_gap,
    })
}

pub(crate) fn count_hunk_lines(patch: &str, marker: char) -> u64 {
    patch
        .lines()
        .skip_while(|line| !line.starts_with(GITLAB_HUNK_PREFIX))
        .filter(|line| line.starts_with(marker))
        .count() as u64
}

fn is_binary_diff(diff: &str) -> bool {
    let mut rows = diff.lines().filter(|row| !row.is_empty());
    matches!((rows.next(), rows.next()), (Some(row), None)
        if row.starts_with(GITLAB_BINARY_ROW_PREFIX) && row.ends_with(GITLAB_BINARY_ROW_SUFFIX))
}

fn comment_anchor(value: &Value) -> Result<Option<CommentAnchor>> {
    let Some(position) = wire::optional_object(value, "position")? else {
        return Ok(None);
    };
    if wire::text(position, "position_type")? != "text" {
        return Ok(None);
    }
    let new_line = wire::optional_count(position, "new_line")?;
    let (side, path, line) = match new_line {
        Some(line) => (
            DiffSide::Modified,
            wire::repository_relative_path_field(position, "new_path")?,
            Some(line),
        ),
        None => (
            DiffSide::Original,
            wire::repository_relative_path_field(position, "old_path")?,
            wire::optional_count(position, "old_line")?,
        ),
    };
    Ok(Some(CommentAnchor {
        path,
        side,
        line,
        commit_oid: wire::optional_commit_oid(position, "head_sha")?,
    }))
}
fn author_or_ghost(value: &Value) -> Result<String> {
    match wire::optional_object(value, "author")? {
        Some(author) => wire::text(author, "username"),
        None => Ok(crate::github::GHOST_LOGIN.to_owned()),
    }
}
pub fn parse_comment(value: &Value) -> Result<ReviewComment> {
    Ok(ReviewComment {
        id: wire::count(value, "id")?.to_string(),
        author: author_or_ghost(value)?,
        body: wire::prose(value, "body")?,
        created_at: Timestamp::from_field(value, "created_at")?,
        anchor: comment_anchor(value)?,
        issue_note: wire::optional_object(value, "position")?.is_none(),
    })
}

struct NewestNoteProbe {
    newest_updated_at: Option<Timestamp>,
    server_at: i64,
}

pub fn parse_discussion(value: &Value) -> Result<ReviewThread> {
    let notes = wire::list(value, "notes")?;
    if notes.is_empty() {
        return Err(wire::rejected("discussion notes"));
    }
    let comments = notes.iter().map(parse_comment).collect::<Result<Vec<_>>>()?;
    let anchor = comments.iter().find_map(|comment| comment.anchor.clone());
    let mut resolvable = 0;
    let mut unresolved = 0;
    for note in notes {
        if wire::optional_flag(note, "resolvable")? == Some(true) {
            resolvable += 1;
            if wire::flag(note, "resolved")? {
            } else {
                unresolved += 1;
            }
        }
    }
    Ok(ReviewThread {
        id: wire::text(value, "id")?,
        resolved: resolvable > 0 && unresolved == 0,
        anchor,
        comments,
        resolvable: resolvable > 0,
        replyable: notes.iter().all(|note| !is_system_note(note)),
        viewer_authored: Vec::new(),
    })
}

fn is_system_note(note: &Value) -> bool {
    matches!(wire::optional_flag(note, "system"), Ok(Some(true)) | Err(_))
}
pub fn parse_approvals(value: &Value) -> Result<ApprovalState> {
    let approvers = wire::list(value, "approved_by")?
        .iter()
        .map(|entry| {
            Ok(Approval {
                username: wire::text(wire::object(entry, "user")?, "username")?,
                approved_at: Timestamp::optional_from_field(entry, "approved_at")?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(ApprovalState {
        required: wire::optional_count(value, "approvals_required")?,
        granted: approvers.len() as u64,
        approvers,
        approved: wire::flag(value, "approved")?,
    })
}

fn parse_approval_confirmation(value: &Value, account: &AccountId) -> Result<()> {
    let approvers = wire::list(value, "approved_by")?;
    let mut caller_approved = false;
    for entry in approvers {
        let user = wire::object(entry, "user")?;
        let id = wire::count(user, "id")?;
        caller_approved |= id.to_string() == account.as_str();
    }
    if !caller_approved || wire::optional_flag(value, "user_has_approved")? == Some(false) {
        return Err(wire::rejected("approval by authenticated account"));
    }
    Ok(())
}
fn ran_for_merge(pipeline: &Value, number: u64) -> Result<bool> {
    let merged = MERGE_PIPELINE_REFS.map(|kind| format!("refs/merge-requests/{number}/{kind}"));
    Ok(wire::optional_text(pipeline, "ref")?.is_some_and(|ran| merged.contains(&ran)))
}

fn check_state(value: &Value) -> Result<(CheckStatus, Option<CheckConclusion>)> {
    Ok(match wire::text(value, "status")?.as_str() {
        "created" | "pending" | "preparing" | "waiting_for_resource" | "scheduled" => {
            (CheckStatus::Queued, None)
        }
        "running" | "canceling" => (CheckStatus::Running, None),
        "manual" => (CheckStatus::Manual, Some(CheckConclusion::ActionRequired)),
        "success" => (CheckStatus::Completed, Some(CheckConclusion::Success)),
        "failed" => (CheckStatus::Completed, Some(CheckConclusion::Failure)),
        "canceled" => (CheckStatus::Completed, Some(CheckConclusion::Cancelled)),
        "skipped" => (CheckStatus::Completed, Some(CheckConclusion::Skipped)),
        _ => (CheckStatus::Completed, None),
    })
}
fn pipeline_name(id: impl std::fmt::Display) -> String {
    format!("Pipeline {id}")
}

pub fn parse_pipeline(value: &Value, expected_head: &str) -> Result<CheckRun> {
    let head_oid = wire::commit_oid_field(value, "sha")?;
    if head_oid != expected_head {
        return Err(wire::rejected("pipeline SHA"));
    }
    let (status, conclusion) = check_state(value)?;
    let completed_at = match status {
        CheckStatus::Completed => Timestamp::optional_from_field(value, GITLAB_UPDATED_AT_FIELD)?,
        CheckStatus::Queued | CheckStatus::Running | CheckStatus::Manual => None,
    };
    let id = wire::count(value, "id")?.to_string();
    let name = pipeline_name(&id);
    let run_id = id.clone();
    Ok(CheckRun {
        name: name.clone(),
        id,
        workflow: Some(name),
        job_id: None,
        status,
        conclusion,
        head_oid,
        web_url: wire::optional_https_url(value, "web_url")?,
        started_at: Timestamp::optional_from_field(value, "created_at")?,
        completed_at,
        run_id: Some(run_id),
        run_number: wire::optional_count(value, "iid")?,
        attempt: None,
        failure_excerpt: None,
    })
}

fn superseded_pipelines(pipelines: &[Value]) -> Result<BTreeSet<String>> {
    let mut newest = BTreeMap::new();
    let mut superseded = BTreeSet::new();
    for pipeline in pipelines {
        let (Some(source), Some(branch)) =
            (wire::optional_raw(pipeline, "source")?, wire::optional_raw(pipeline, "ref")?)
        else {
            continue;
        };
        if source == GITLAB_CHILD_PIPELINE_SOURCE {
            continue;
        }
        let id = wire::count(pipeline, "id")?;
        if let Some(other) = newest.insert((source, branch), id) {
            superseded.insert(other.min(id).to_string());
            newest.insert((source, branch), other.max(id));
        }
    }
    Ok(superseded)
}

fn map_pipeline_page(page: Page<Value>, expected_head: &str) -> Result<Page<CheckRun>> {
    let mut items = Vec::with_capacity(page.items.len());
    for value in &page.items {
        if wire::commit_oid_field(value, "sha")? == expected_head {
            items.push(parse_pipeline(value, expected_head)?);
        }
    }
    Ok(Page {
        items,
        next: page.next,
        rate_limit: page.rate_limit,
        visited_pages: page.visited_pages,
    })
}

pub fn parse_job(value: &Value, expected_head: &str) -> Result<CheckRun> {
    let head_oid = wire::commit_oid_field(wire::object(value, "commit")?, "id")?;
    if head_oid != expected_head {
        return Err(wire::rejected("job commit SHA"));
    }
    let (status, conclusion) = check_state(value)?;
    let pipeline = value.get("pipeline").filter(|pipeline| !pipeline.is_null());
    let pipeline_id = pipeline.map(|pipeline| wire::count(pipeline, "id")).transpose()?;
    let workflow = pipeline_id.map(pipeline_name);
    let run_id = pipeline_id.map(|id| id.to_string());
    let run_number =
        pipeline.map(|pipeline| wire::optional_count(pipeline, "iid")).transpose()?.flatten();
    let failure_excerpt = match conclusion {
        Some(CheckConclusion::Failure) => {
            wire::optional_raw(value, "failure_reason")?.and_then(failure_excerpt)
        }
        _ => None,
    };
    let id = wire::count(value, "id")?.to_string();
    Ok(CheckRun {
        id: id.clone(),
        name: wire::text(value, "name")?,
        workflow,
        job_id: Some(id),
        status,
        conclusion,
        head_oid,
        web_url: wire::optional_https_url(value, "web_url")?,
        started_at: Timestamp::optional_from_field(value, "started_at")?,
        completed_at: Timestamp::optional_from_field(value, "finished_at")?,
        run_id,
        run_number,
        attempt: None,
        failure_excerpt,
    })
}

pub fn number_job_attempts(jobs: &mut [CheckRun]) -> Result<()> {
    let ids = jobs
        .iter()
        .map(|job| job.id.parse::<u64>().map_err(|_| wire::rejected("job id")))
        .collect::<Result<Vec<_>>>()?;
    let mut ids_by_name: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for (job, id) in jobs.iter().zip(&ids) {
        ids_by_name.entry(job.name.clone()).or_default().push(*id);
    }
    for retries in ids_by_name.values_mut() {
        retries.sort_unstable();
    }
    for (job, id) in jobs.iter_mut().zip(&ids) {
        let position = ids_by_name
            .get(&job.name)
            .and_then(|retries| retries.binary_search(id).ok())
            .ok_or_else(|| wire::rejected("job attempt"))?;
        job.attempt = Some(u32::try_from(position + 1).map_err(|_| wire::rejected("job attempt"))?);
    }
    Ok(())
}

pub fn parse_commit_status(value: &Value, expected_head: &str) -> Result<CheckRun> {
    let head_oid = wire::commit_oid_field(value, "sha")?;
    if head_oid != expected_head {
        return Err(wire::rejected("commit status SHA"));
    }
    let (status, conclusion) = check_state(value)?;
    Ok(CheckRun {
        id: wire::count(value, "id")?.to_string(),
        name: wire::text(value, "name")?,
        workflow: None,
        job_id: None,
        status,
        conclusion,
        head_oid,
        web_url: wire::optional_https_url(value, "target_url")?,
        started_at: Timestamp::optional_from_field(value, "started_at")?,
        completed_at: Timestamp::optional_from_field(value, "finished_at")?,
        run_id: None,
        run_number: None,
        attempt: None,
        failure_excerpt: None,
    })
}

pub(crate) fn gitlab_merge_requests_query(state: &'static str) -> Vec<(&'static str, String)> {
    let mut query = page_query();
    query.push((GITLAB_QUERY_STATE_KEY, state.to_owned()));
    query.push((
        GITLAB_QUERY_MERGE_STATUS_RECHECK_KEY,
        GITLAB_QUERY_MERGE_STATUS_RECHECK.to_owned(),
    ));
    query.push((GITLAB_ORDER_BY_KEY, GITLAB_ORDER_BY_CREATED_AT.to_owned()));
    query.push((GITLAB_SORT_KEY, GITLAB_SORT_ASCENDING.to_owned()));
    query.push((GITLAB_LABEL_DETAILS_KEY, GITLAB_LABEL_DETAILS_ENABLED.to_owned()));
    query
}
