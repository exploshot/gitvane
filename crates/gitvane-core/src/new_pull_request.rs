use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use git_engine::{RevisionBlobSource, StackRepository};
use providers::contract::dto::WriteOutcome;
use providers::contract::identity;
use providers::transport::pagination::PageCursor;
use shared_errors::{CodeIndexSkip, DispatchPhase, Error, Result};
use shared_types::provider::{ProviderKind, ProviderPullRequestAction, ProviderRepository};
use shared_types::text_safety::is_bidi_control;
use shared_types::{BranchRef, RefKind};
use store::SqlStore;
use workspace_runtime::blocking::run_blocking;

use crate::cli_provider::{LinkedAccount, LinkedAccountLookup, find_linked_account};
use crate::guarded_pull_request::{discover_remotes, linked_remote_name, preferred_remote};
use crate::provider_adapter::{Adapter, NewPullRequest};
use crate::provider_commands::repository_identity;
use crate::provider_service::{
    ProviderService, change_standing_on_provider, open_pull_request_on_provider,
};
use crate::repository_provider_links::{
    RemoteRepositoryIdentitySnapshot, RepositoryLinkDiscovery, provider_origin_port,
    remote_matches_repository,
};

pub const MAX_PULL_REQUEST_BODY_BYTES: usize = 65_536;
const TEXT_OPERATION: &str = "new_pull_request_text";
const MERGE_BASE_WALK_COMMITS: usize = 1;
const HEAD_LOOKUP_MAX_PAGES: usize = 20;
const REMOTE_HEAD: &str = "HEAD";
const REMOTE_ELSEWHERE: &str = "the remote of this branch is not on the connected server";
const UNKNOWN_LABEL: &str = "the repository has no such label";
const DETACHED_BASE: &str = "the chosen base branch is not on the server";
const UNCONFIRMED_REQUEST: &str = "the server did not confirm reviewers or labels";
const READ_ONLY_REQUEST: &str = "the account may not set reviewers or labels";
const UNKNOWN_TARGET: &str = "the chosen repository is neither this one nor its parent";
const MISSING_HEAD: &str = "the branch to open the pull request from no longer exists";

const GITHUB_TEMPLATES: &[&str] = &[
    ".github/pull_request_template.md",
    ".github/PULL_REQUEST_TEMPLATE.md",
    "pull_request_template.md",
    "PULL_REQUEST_TEMPLATE.md",
    "docs/pull_request_template.md",
    "docs/PULL_REQUEST_TEMPLATE.md",
];
const GITHUB_TEMPLATE_DIRECTORIES: &[&str] = &[
    ".github/PULL_REQUEST_TEMPLATE",
    ".github/pull_request_template",
    "PULL_REQUEST_TEMPLATE",
    "pull_request_template",
    "docs/PULL_REQUEST_TEMPLATE",
    "docs/pull_request_template",
];
const GITLAB_TEMPLATE_DIRECTORIES: &[&str] = &[".gitlab/merge_request_templates"];
const TEMPLATE_EXTENSION: &str = ".md";
const MAX_TEMPLATE_CHOICES: usize = 20;
const UNKNOWN_TEMPLATE: &str = "the repository has no template of this name";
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

#[derive(Debug, Clone)]
pub struct PullRequestOffer {
    pub repository: ProviderRepository,
    pub targets: Vec<String>,
    pub borrowed_from: Option<String>,
    pub fork: Option<ProviderRepository>,
    pub remote_name: String,
    pub head_branch: String,
    pub head_state: HeadState,
    pub bases: Vec<String>,
    pub base_branch: String,
    pub title: String,
    pub body: String,
    pub labels: std::result::Result<Vec<String>, String>,
    pub template_failure: Option<String>,
    pub templates: Vec<PullRequestTemplate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestTemplate {
    pub name: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadState {
    Published,
    Ahead,
    Diverged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestSubmission {
    Opened(u64),
    AlreadyOpen { number: u64, web_url: String },
    Unsure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadChoice {
    pub branch: String,
    pub remote: Option<String>,
}

pub(crate) struct Text {
    title: String,
    body: String,
    bases: Vec<String>,
    head_state: HeadState,
    template_failure: Option<Error>,
    templates: Vec<PullRequestTemplate>,
    choices_failure: Option<Error>,
}

impl Text {
    pub(crate) fn description(self) -> Result<String> {
        match self.template_failure {
            Some(failure) => Err(failure),
            None => Ok(self.body),
        }
    }

    pub(crate) fn named_description(self, name: &str) -> Result<String> {
        if let Some(failure) = self.choices_failure {
            return Err(failure);
        }
        let known: Vec<&str> = self.templates.iter().map(|found| found.name.as_str()).collect();
        match self.templates.iter().find(|found| found.name == name) {
            Some(found) => Ok(found.body.clone()),
            None => Err(invalid(&format!("{UNKNOWN_TEMPLATE}; found: {}", known.join(", ")))),
        }
    }
}

struct Server<'a> {
    provider: &'a ProviderService,
    connection_id: String,
    linked: LinkedAccount,
    discovery: RepositoryLinkDiscovery,
    own: ProviderRepository,
}

impl Server<'_> {
    fn linked_endpoint(&self) -> Result<(&str, u16, &str)> {
        Ok((
            self.linked.account.host.as_str(),
            provider_origin_port(&self.linked.account.origin)?,
            self.linked.full_path.as_str(),
        ))
    }

    fn remote(&self, name: &str) -> Result<&RemoteRepositoryIdentitySnapshot> {
        let host = &self.linked.account.host;
        self.discovery
            .identities
            .iter()
            .find(|remote| {
                remote.remote_name == name && remote.host.eq_ignore_ascii_case(host.as_str())
            })
            .ok_or_else(|| invalid(REMOTE_ELSEWHERE))
    }

    async fn repository_at(&self, full_path: &str) -> Result<(ProviderRepository, Option<String>)> {
        let connection = self.provider.connection(&self.connection_id).await?;
        let locator = identity::RepositoryLocator::parse(full_path)?;
        let detail = connection.adapter.repository(&locator).await?;
        let repository = ProviderRepository {
            connection_id: self.connection_id.clone(),
            remote_id: detail.remote_id.as_str().to_owned(),
            full_path: detail.full_path,
            web_url: detail.web_url,
            can_write: detail.permissions.write,
        };
        Ok((repository, detail.default_branch))
    }

    async fn head_repository(&self, remote: &str) -> Result<ProviderRepository> {
        let remote = self.remote(remote)?;
        let (host, port, full_path) = self.linked_endpoint()?;
        if remote_matches_repository(remote, host, port, full_path) {
            return Ok(self.own.clone());
        }
        Ok(self.repository_at(&remote.full_path).await?.0)
    }

    async fn writable_head(&self) -> Result<Option<(String, ProviderRepository)>> {
        let names: BTreeSet<&str> =
            self.discovery.identities.iter().map(|remote| remote.remote_name.as_str()).collect();
        for name in names {
            if self.remote(name).is_err() {
                continue;
            }
            let found = self.head_repository(name).await?;
            if found.can_write {
                return Ok(Some((name.to_owned(), found)));
            }
        }
        Ok(None)
    }

    fn remote_of(&self, full_path: &str) -> Result<Option<String>> {
        let (host, port, _) = self.linked_endpoint()?;
        let names: BTreeSet<&str> = self
            .discovery
            .identities
            .iter()
            .filter(|remote| remote_matches_repository(remote, host, port, full_path))
            .map(|remote| remote.remote_name.as_str())
            .collect();
        Ok(preferred_remote(&names).map(str::to_owned))
    }
}

pub async fn offer_pull_request(
    sql: &SqlStore,
    provider: &ProviderService,
    (checkout, canonical_git_dir): (PathBuf, PathBuf),
    head: HeadChoice,
    (base_branch, target): (Option<String>, Option<String>),
) -> Result<Option<PullRequestOffer>> {
    let discovery = discover_remotes(&checkout, &canonical_git_dir).await?;
    let linked = match find_linked_account(sql, discovery.clone()).await? {
        LinkedAccountLookup::NoProviderAccount => return Ok(None),
        lookup => lookup.into_linked()?,
    };
    provider.restore_once().await?;
    let connection_id = linked.profile.account.connection_id.clone();
    let connection = match provider.connection(&connection_id).await {
        Err(Error::ProviderAccountNotConnected) => return Ok(None),
        connection => connection?,
    };
    if !connection.can_review() {
        return Ok(None);
    }
    let cached = linked.cached_repository(sql).await?;
    let locator = identity::RepositoryLocator::parse(&cached.full_path)?;
    let detail = connection.adapter.repository(&locator).await?;
    let own = ProviderRepository {
        connection_id: connection_id.clone(),
        remote_id: cached.remote_repository_id,
        full_path: cached.full_path,
        web_url: detail.web_url,
        can_write: detail.permissions.write,
    };
    let kind = linked.profile.account.kind;
    let server = Server { provider, connection_id, linked, discovery, own };
    let parent = match detail.upstream_full_path.as_deref() {
        Some(full_path) => Some(server.repository_at(full_path).await?),
        None => None,
    };
    let choices: Vec<_> =
        parent.into_iter().chain([(server.own.clone(), detail.default_branch)]).collect();
    let targets = choices.iter().map(|(choice, _)| choice.full_path.clone()).collect();
    let (repository, default_branch) = choices
        .into_iter()
        .find(|(choice, _)| target.as_ref().is_none_or(|wanted| choice.full_path == *wanted))
        .ok_or_else(|| invalid(UNKNOWN_TARGET))?;
    let labels = match repository.can_write {
        true => {
            let identity = repository_identity(connection.adapter.scope(), &repository)?;
            connection.adapter.repository_labels(&identity).await.map_err(|error| error.to_string())
        }
        false => Ok(Vec::new()),
    };
    let own_remote = linked_remote_name(&server.discovery, server.linked_endpoint()?, None)?;
    let (base_remote, borrowed_from) = match server.remote_of(&repository.full_path)? {
        Some(remote) => (remote, None),
        None => (own_remote.clone(), Some(server.own.full_path.clone())),
    };
    let mut remote_name = match &head.remote {
        Some(remote) => remote.clone(),
        None => match upstream_remote(&checkout, &head.branch)? {
            Some(remote) => remote,
            None => own_remote,
        },
    };
    let mut source = server.head_repository(&remote_name).await?;
    if !source.can_write
        && head.remote.is_none()
        && let Some((name, found)) = server.writable_head().await?
    {
        remote_name = name;
        source = found;
    }
    let fork = (source.remote_id != repository.remote_id).then_some(source);
    let base_branch = base_branch.or(default_branch);
    let (remote, branch, base) = (remote_name.clone(), head.branch.clone(), base_branch.clone());
    let text = run_blocking(TEXT_OPERATION, move || {
        offered_text(&checkout, (&remote, &base_remote), &branch, base.as_deref(), kind)
    })
    .await?;
    let base_branch = match base_branch {
        Some(base) => base,
        None => text.bases.first().cloned().ok_or_else(|| invalid(DETACHED_BASE))?,
    };
    Ok(Some(PullRequestOffer {
        repository,
        targets,
        borrowed_from,
        fork,
        remote_name,
        head_branch: head.branch,
        head_state: text.head_state,
        bases: text.bases,
        base_branch,
        title: text.title,
        body: text.body,
        labels,
        template_failure: text
            .template_failure
            .or(text.choices_failure)
            .map(|failure| failure.to_string()),
        templates: text.templates,
    }))
}

fn upstream_remote(checkout: &Path, head: &str) -> Result<Option<String>> {
    let refs = git_engine::list_branch_refs(path_text(checkout)?)?;
    let upstream = refs
        .iter()
        .find(|branch| matches!(branch.kind, RefKind::LocalBranch) && branch.name == head)
        .and_then(|branch| branch.upstream.as_deref());
    Ok(upstream.and_then(|upstream| {
        refs.iter()
            .find(|branch| branch.full_name == upstream || branch.name == upstream)
            .and_then(|branch| branch.remote_name.clone())
    }))
}

fn path_text(checkout: &Path) -> Result<&str> {
    checkout
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: checkout.to_path_buf() })
}

pub(crate) fn offered_text(
    checkout: &Path,
    (head_remote, base_remote): (&str, &str),
    head: &str,
    base: Option<&str>,
    kind: ProviderKind,
) -> Result<Text> {
    let path = path_text(checkout)?;
    let refs = git_engine::list_branch_refs(path)?;
    let tip = |branches: &[(&str, &str)], wanted: &str| {
        branches.iter().find(|(name, _)| *name == wanted).map(|(_, oid)| (*oid).to_owned())
    };
    let bases_published = published_on(&refs, base_remote);
    let remote_tip = tip(&published_on(&refs, head_remote), head);
    let local = refs
        .iter()
        .find(|branch| matches!(branch.kind, RefKind::LocalBranch) && branch.name == head)
        .map(|branch| branch.target_sha.clone());
    let walker = StackRepository::open(path, MERGE_BASE_WALK_COMMITS)?;
    let head_state = match (&local, &remote_tip) {
        (None, _) => HeadState::Published,
        (Some(_), None) => HeadState::Ahead,
        (Some(local), Some(remote)) if local == remote => HeadState::Published,
        (Some(local), Some(remote)) => match walker.merge_base(remote, local)? {
            Some(common) if common == *local => HeadState::Published,
            Some(common) if common == *remote => HeadState::Ahead,
            _ => HeadState::Diverged,
        },
    };
    let head_oid = match head_state {
        HeadState::Published => remote_tip.or(local),
        HeadState::Ahead | HeadState::Diverged => local,
    }
    .ok_or_else(|| invalid(MISSING_HEAD))?;
    let bases: Vec<String> = bases_published
        .iter()
        .filter(|(name, _)| head_remote != base_remote || *name != head)
        .map(|(name, _)| (*name).to_owned())
        .collect();
    let Some(base_oid) = base.and_then(|base| tip(&bases_published, base)) else {
        let title = branch_title(head);
        let body = String::new();
        return Ok(Text {
            title,
            body,
            bases,
            head_state,
            template_failure: None,
            templates: Vec::new(),
            choices_failure: None,
        });
    };
    let messages = match walker.merge_base(&base_oid, &head_oid)? {
        Some(common) => commit_messages(path, &common, &head_oid)?,
        None => Vec::new(),
    };
    let (template, template_failure) = match pull_request_template(path, &base_oid, kind) {
        Ok(template) => (template, None),
        Err(failure) => (None, Some(failure)),
    };
    let (templates, choices_failure) = match pull_request_template_choices(path, &base_oid, kind) {
        Ok(templates) => (templates, None),
        Err(failure) => (Vec::new(), Some(failure)),
    };
    let (title, body) = pull_request_text(head, &messages, template);
    Ok(Text { title, body, bases, head_state, template_failure, templates, choices_failure })
}

fn published_on<'a>(refs: &'a [BranchRef], remote: &str) -> Vec<(&'a str, &'a str)> {
    let prefix = format!("refs/remotes/{remote}/");
    refs.iter()
        .filter(|branch| matches!(branch.kind, RefKind::RemoteBranch))
        .filter_map(|branch| {
            let name = branch.full_name.strip_prefix(&prefix)?;
            (name != REMOTE_HEAD).then_some((name, branch.target_sha.as_str()))
        })
        .collect()
}

fn commit_messages(path: &str, base_oid: &str, head_oid: &str) -> Result<Vec<String>> {
    match git_engine::read_changelog_commits(path, base_oid, head_oid) {
        Ok(commits) => Ok(commits
            .into_iter()
            .filter(|commit| !commit.is_merge)
            .map(|commit| commit.message)
            .collect()),
        Err(
            error @ (Error::OutputLimitExceeded { .. } | Error::Git { .. } | Error::HistoryNotHere),
        ) => {
            tracing::warn!(code = error.code(), "commit messages are not usable as description");
            Ok(Vec::new())
        }
        Err(error) => Err(error),
    }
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

pub fn pull_request_template_choices(
    repository_path: &str,
    base_oid: &str,
    kind: ProviderKind,
) -> Result<Vec<PullRequestTemplate>> {
    let directories = match kind {
        ProviderKind::GitHub => GITHUB_TEMPLATE_DIRECTORIES,
        ProviderKind::GitLab => GITLAB_TEMPLATE_DIRECTORIES,
        ProviderKind::Forgejo => &[],
    };
    let source = RevisionBlobSource::open(repository_path)?;
    let commit = source.revision(base_oid)?;
    let mut choices: Vec<PullRequestTemplate> = Vec::new();
    for directory in directories {
        for file in commit.blob_names_in(directory, TEMPLATE_EXTENSION)? {
            let Some(name) = file.strip_suffix(TEMPLATE_EXTENSION).map(plain_text) else {
                continue;
            };
            if choices.len() == MAX_TEMPLATE_CHOICES
                || choices.iter().any(|choice| choice.name == name)
            {
                continue;
            }
            let path = format!("{directory}/{file}");
            match commit.read_blob_text_bounded(&path, MAX_PULL_REQUEST_BODY_BYTES) {
                Ok(Some(text)) => {
                    choices.push(PullRequestTemplate { name, body: plain_text(&text) });
                }
                Ok(None)
                | Err(Error::CodeIndexSkipped { reason: CodeIndexSkip::Oversize { .. } }) => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(choices)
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
    let body = match template {
        Some(template) => template,
        None => {
            let mut bodies: Vec<String> = messages
                .iter()
                .rev()
                .map(|message| split(message).1)
                .filter(|body| !body.is_empty())
                .collect();
            bodies.dedup();
            bounded(plain_text(&bodies.join("\n\n")))
        }
    };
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
            | Error::ProviderAppBlocked { .. }
            | Error::ProviderSignOnRequired { .. }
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
    let mut failed = Ok(());
    for action in requests.actions() {
        let sent = send_request(adapter, repository, number, head, &action).await;
        failed = failed.and(sent);
    }
    failed
}

async fn send_request(
    adapter: &Adapter,
    repository: &identity::RepositoryIdentity,
    number: u64,
    head: &str,
    action: &ProviderPullRequestAction,
) -> Result<()> {
    if let ProviderPullRequestAction::SetLabels { labels } = action {
        let known = adapter.repository_labels(repository).await?;
        if labels.iter().any(|label| !known.contains(label)) {
            return Err(invalid(UNKNOWN_LABEL));
        }
    }
    let outcome = adapter.pull_request_action(repository, number, head, action).await?;
    if matches!(outcome, WriteOutcome::Uncertain { .. }) {
        return Err(invalid(UNCONFIRMED_REQUEST));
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

async fn open_from(
    provider: &ProviderService,
    repository: &ProviderRepository,
    new: &NewPullRequest,
) -> Result<Option<(u64, String)>> {
    let connection = provider.connection(&repository.connection_id).await?;
    let identity = repository_identity(connection.adapter.scope(), repository)?;
    let source = match &new.fork {
        Some(fork) => fork,
        None => repository,
    };
    let mut cursor = PageCursor::First;
    for _ in 0..HEAD_LOOKUP_MAX_PAGES {
        let head = (source.full_path.as_str(), new.source.as_str());
        let page = connection.adapter.requests_from(&identity, head, cursor).await?;
        let next = page.cursor();
        let found = page.items.into_iter().find(|request| {
            request.source.ref_name == new.source
                && request.target.ref_name == new.target
                && request
                    .source
                    .repository_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == source.remote_id)
        });
        if let Some(request) = found {
            return Ok(Some((request.number, request.web_url)));
        }
        match next {
            Some(next) => cursor = next,
            None => break,
        }
    }
    Ok(None)
}

pub fn may_have_been_created(error: &Error) -> bool {
    matches!(error, Error::Dispatch { phase: DispatchPhase::PostSend, .. })
        && creation_outcome_unknown(error)
}

pub async fn submit_pull_request(
    provider: &ProviderService,
    repository: ProviderRepository,
    new: &NewPullRequest,
) -> Result<PullRequestSubmission> {
    if let Some((number, web_url)) = open_from(provider, &repository, new).await? {
        return Ok(PullRequestSubmission::AlreadyOpen { number, web_url });
    }
    match open_pull_request_on_provider(provider, repository.clone(), new).await {
        Ok(Some(number)) => return Ok(PullRequestSubmission::Opened(number)),
        Ok(None) => {}
        Err(error) if may_have_been_created(&error) => {
            tracing::warn!(code = error.code(), "a pull request was not confirmed");
        }
        Err(error) => return Err(error),
    }
    match open_from(provider, &repository, new).await {
        Ok(Some((number, _))) => Ok(PullRequestSubmission::Opened(number)),
        Ok(None) => Ok(PullRequestSubmission::Unsure),
        Err(error) => {
            tracing::warn!(code = error.code(), "an unconfirmed pull request was not found");
            Ok(PullRequestSubmission::Unsure)
        }
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
