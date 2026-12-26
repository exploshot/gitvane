use std::path::{Path, PathBuf};

use git_engine::{RevisionBlobSource, StackRepository};
use providers::contract::dto::WriteOutcome;
use providers::contract::identity;
use shared_errors::{CodeIndexSkip, DispatchPhase, Error, Result};
use shared_types::provider::{ProviderKind, ProviderPullRequestAction, ProviderRepository};
use shared_types::text_safety::is_bidi_control;
use shared_types::{BranchRef, RefKind};
use store::SqlStore;
use workspace_runtime::blocking::run_blocking;

use crate::cli_provider::{LinkedAccount, LinkedAccountLookup, find_linked_account};
use crate::guarded_pull_request::{discover_remotes, linked_remote_name};
use crate::provider_adapter::{Adapter, NewPullRequest, repository_identity};
use crate::provider_service::{
    ProviderService, change_standing_on_provider, open_pull_request_on_provider,
};
use crate::repository_provider_links::{RepositoryLinkDiscovery, provider_origin_port};

pub const MAX_PULL_REQUEST_BODY_BYTES: usize = 65_536;
const BRANCH_OPERATION: &str = "new_pull_request_branches";
const TEXT_OPERATION: &str = "new_pull_request_text";
const MERGE_BASE_WALK_COMMITS: usize = 1;
const REMOTE_HEAD: &str = "HEAD";
const DETACHED_BASE: &str = "the chosen base branch is not on the server";
const UNCONFIRMED_REQUEST: &str = "the server did not confirm reviewers or labels";
const READ_ONLY_REQUEST: &str = "the account may not set reviewers or labels";
const MISSING_HEAD: &str = "the branch to open the pull request from no longer exists";

const GITHUB_TEMPLATES: &[&str] = &[
    ".github/pull_request_template.md",
    ".github/PULL_REQUEST_TEMPLATE.md",
    "pull_request_template.md",
    "PULL_REQUEST_TEMPLATE.md",
    "docs/pull_request_template.md",
    "docs/PULL_REQUEST_TEMPLATE.md",
];
const GITLAB_TEMPLATES: &[&str] =
    &[".gitlab/merge_request_templates/Default.md", ".gitlab/merge_request_templates/default.md"];
const FORGEJO_TEMPLATES: &[&str] = &[
    ".forgejo/pull_request_template.md",
    ".forgejo/PULL_REQUEST_TEMPLATE.md",
    ".gitea/pull_request_template.md",
    ".gitea/PULL_REQUEST_TEMPLATE.md",
    ".github/pull_request_template.md",
    ".github/PULL_REQUEST_TEMPLATE.md",
    "pull_request_template.md",
    "PULL_REQUEST_TEMPLATE.md",
    "docs/pull_request_template.md",
    "docs/PULL_REQUEST_TEMPLATE.md",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestOffer {
    pub repository: ProviderRepository,
    pub remote_name: String,
    pub head_branch: String,
    pub bases: Vec<String>,
    pub base_branch: String,
    pub title: String,
    pub body: String,
    pub push_needed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullRequestSubmission {
    Opened(u64),
    Unsure,
}

pub(crate) struct Text {
    title: String,
    pub(crate) body: String,
    bases: Vec<String>,
    push_needed: bool,
}

pub async fn offer_pull_request(
    sql: &SqlStore,
    provider: &ProviderService,
    (checkout, canonical_git_dir): (PathBuf, PathBuf),
    head_branch: String,
    base_branch: Option<String>,
) -> Result<Option<PullRequestOffer>> {
    let discovery = discover_remotes(&checkout, &canonical_git_dir).await?;
    let linked = match find_linked_account(sql, discovery.clone()).await? {
        LinkedAccountLookup::NoProviderAccount => return Ok(None),
        lookup => lookup.into_linked()?,
    };
    provider.restore_once().await?;
    let connection = match provider.connection(&linked.profile.account.connection_id).await {
        Err(Error::ProviderAccountNotConnected) => return Ok(None),
        connection => connection?,
    };
    if !connection.can_review() {
        return Ok(None);
    }
    let cached = linked.cached_repository(sql).await?;
    let locator = identity::RepositoryLocator::parse(&cached.full_path)?;
    let detail = connection.adapter.repository(&locator).await?;
    let repository = ProviderRepository {
        connection_id: linked.profile.account.connection_id.clone(),
        remote_id: cached.remote_repository_id,
        full_path: cached.full_path,
        web_url: detail.web_url,
        can_write: true,
    };
    let remote_name = remote_of(&linked, &discovery)?;
    let base_branch = base_branch.or(detail.default_branch);
    let kind = linked.profile.account.kind;
    let (remote, head, base) = (remote_name.clone(), head_branch.clone(), base_branch.clone());
    let text = run_blocking(TEXT_OPERATION, move || {
        offered_text(&checkout, &remote, &head, base.as_deref(), kind)
    })
    .await?;
    let base_branch = match base_branch {
        Some(base) => base,
        None => text.bases.first().cloned().ok_or_else(|| invalid(DETACHED_BASE))?,
    };
    Ok(Some(PullRequestOffer {
        repository,
        remote_name,
        head_branch,
        bases: text.bases,
        base_branch,
        title: text.title,
        body: text.body,
        push_needed: text.push_needed,
    }))
}

fn remote_of(linked: &LinkedAccount, discovery: &RepositoryLinkDiscovery) -> Result<String> {
    let repository = (
        linked.account.host.as_str(),
        provider_origin_port(&linked.account.origin)?,
        linked.full_path.as_str(),
    );
    linked_remote_name(discovery, repository, None)
}

pub(crate) fn offered_text(
    checkout: &Path,
    remote: &str,
    head: &str,
    base: Option<&str>,
    kind: ProviderKind,
) -> Result<Text> {
    let path = checkout
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: checkout.to_path_buf() })?;
    let refs = git_engine::list_branch_refs(path)?;
    let on_remote = |branch: &BranchRef| {
        matches!(branch.kind, RefKind::RemoteBranch)
            && branch.remote_name.as_deref() == Some(remote)
    };
    let remote_prefix = format!("refs/remotes/{remote}/");
    let published: Vec<(&str, &str)> = refs
        .iter()
        .filter(|branch| on_remote(branch))
        .filter_map(|branch| {
            let name = branch.full_name.strip_prefix(&remote_prefix)?;
            (name != REMOTE_HEAD).then_some((name, branch.target_sha.as_str()))
        })
        .collect();
    let tip = |wanted: &str| {
        published.iter().find(|(name, _)| *name == wanted).map(|(_, oid)| (*oid).to_owned())
    };
    let local = refs
        .iter()
        .find(|branch| matches!(branch.kind, RefKind::LocalBranch) && branch.name == head)
        .map(|branch| branch.target_sha.clone());
    let head_oid = local.clone().or_else(|| tip(head)).ok_or_else(|| invalid(MISSING_HEAD))?;
    let push_needed = local.is_some_and(|local| tip(head).as_ref() != Some(&local));
    let bases: Vec<String> = published
        .iter()
        .filter(|(name, _)| *name != head)
        .map(|(name, _)| (*name).to_owned())
        .collect();
    let Some(base_oid) = base.and_then(tip) else {
        return Ok(Text { title: branch_title(head), body: String::new(), bases, push_needed });
    };
    let messages = match StackRepository::open(path, MERGE_BASE_WALK_COMMITS)?
        .merge_base(&base_oid, &head_oid)?
    {
        Some(common) => git_engine::read_changelog_commits(path, &common, &head_oid)?
            .into_iter()
            .filter(|commit| !commit.is_merge)
            .map(|commit| commit.message)
            .collect(),
        None => Vec::new(),
    };
    let template = pull_request_template(path, &base_oid, kind)?;
    let (title, body) = pull_request_text(head, &messages, template);
    Ok(Text { title, body, bases, push_needed })
}

pub fn pull_request_template(
    repository_path: &str,
    base_oid: &str,
    kind: ProviderKind,
) -> Result<Option<String>> {
    let places = match kind {
        ProviderKind::GitHub => GITHUB_TEMPLATES,
        ProviderKind::GitLab => GITLAB_TEMPLATES,
        ProviderKind::Forgejo => FORGEJO_TEMPLATES,
    };
    let source = RevisionBlobSource::open(repository_path)?;
    let commit = source.revision(base_oid)?;
    for place in places {
        match commit.read_blob_text_bounded(place, MAX_PULL_REQUEST_BODY_BYTES) {
            Ok(Some(text)) => return Ok(Some(plain_text(&text))),
            Ok(None) | Err(Error::CodeIndexSkipped { reason: CodeIndexSkip::Oversize { .. } }) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

pub fn pull_request_text(
    head: &str,
    messages: &[String],
    template: Option<String>,
) -> (String, String) {
    let split = |message: &str| match message.trim().split_once('\n') {
        Some((subject, body)) => (subject.trim().to_owned(), body.trim().to_owned()),
        None => (message.trim().to_owned(), String::new()),
    };
    let title = match messages {
        [only] => split(only).0,
        _ => branch_title(head),
    };
    let body = template.map_or_else(
        || {
            let mut bodies: Vec<String> = messages
                .iter()
                .rev()
                .map(|message| split(message).1)
                .filter(|body| !body.is_empty())
                .collect();
            bodies.dedup();
            bounded(plain_text(&bodies.join("\n\n")))
        },
        |template| template,
    );
    (title, body)
}

fn branch_title(branch: &str) -> String {
    let words = branch.rsplit('/').next().map_or_else(String::new, |leaf| {
        leaf.split(['-', '_']).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
    });
    let mut letters = words.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => words,
    }
}

fn plain_text(text: &str) -> String {
    text.chars()
        .filter(|character| {
            matches!(character, '\n' | '\t')
                || !(character.is_control() || is_bidi_control(*character))
        })
        .collect()
}

fn bounded(mut text: String) -> String {
    let mut end = text.len().min(MAX_PULL_REQUEST_BODY_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

pub fn creation_outcome_unknown(error: &Error) -> bool {
    let cause = match error {
        Error::Dispatch { phase: DispatchPhase::PreSend, .. }
        | Error::MissingCredential { .. }
        | Error::Companion { .. } => return false,
        Error::Dispatch { source, .. } => source.as_ref(),
        other => other,
    };
    !matches!(
        cause,
        Error::Authentication { .. }
            | Error::ProviderRefused { .. }
            | Error::ProviderPermissionDenied { .. }
            | Error::ProviderResponse { status_code: 400..=499, .. }
            | Error::RateLimited { .. }
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestRequests {
    pub reviewers: Vec<String>,
    pub labels: Vec<String>,
}

impl PullRequestRequests {
    pub fn is_empty(&self) -> bool {
        self.reviewers.is_empty() && self.labels.is_empty()
    }

    fn actions(&self) -> impl Iterator<Item = ProviderPullRequestAction> {
        let reviewers = (!self.reviewers.is_empty()).then(|| {
            ProviderPullRequestAction::RequestReviewers { reviewers: self.reviewers.clone() }
        });
        let labels = (!self.labels.is_empty())
            .then(|| ProviderPullRequestAction::SetLabels { labels: self.labels.clone() });
        reviewers.into_iter().chain(labels)
    }
}

pub(crate) async fn send_requests(
    adapter: &Adapter,
    repository: &identity::RepositoryIdentity,
    number: u64,
    head: &str,
    requests: &PullRequestRequests,
) -> Result<()> {
    for action in requests.actions() {
        let outcome = adapter.pull_request_action(repository, number, head, &action).await?;
        if matches!(outcome, WriteOutcome::Uncertain { .. }) {
            return Err(invalid(UNCONFIRMED_REQUEST));
        }
    }
    Ok(())
}

pub async fn request_on_provider(
    provider: &ProviderService,
    repository: ProviderRepository,
    number: u64,
    requests: &PullRequestRequests,
) -> Result<()> {
    let standing = change_standing_on_provider(provider, repository.clone(), number).await?;
    let connection = provider.connection(&repository.connection_id).await?;
    if !connection.can_review() {
        return Err(invalid(READ_ONLY_REQUEST));
    }
    let identity = repository_identity(connection.adapter.scope(), &repository)?;
    send_requests(&connection.adapter, &identity, number, &standing.change.head_oid, requests).await
}

pub async fn submit_pull_request(
    provider: &ProviderService,
    repository: ProviderRepository,
    new: &NewPullRequest,
) -> Result<PullRequestSubmission> {
    match open_pull_request_on_provider(provider, repository, new).await {
        Ok(Some(number)) => Ok(PullRequestSubmission::Opened(number)),
        Ok(None) => Ok(PullRequestSubmission::Unsure),
        Err(error) if creation_outcome_unknown(&error) => {
            tracing::warn!(code = error.code(), "a pull request was not confirmed");
            Ok(PullRequestSubmission::Unsure)
        }
        Err(error) => Err(error),
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
