use std::collections::BTreeMap;
use std::sync::Arc;

use providers::issue_tracker::TrackerIssueQuery;
use shared_errors::{Error, Result};
use shared_types::jira_outbox::JiraQueueAction;
use shared_types::{
    IssueTransition, RepositoryTrackerBinding, TrackerConnection, TrackerIssueListFailure,
    TrackerIssueListOutcome, TrackerIssueOutcome, TrackerIssuePreview, TrackerProjectLookupFailure,
};
use workspace_runtime::reads::IssuePrefixSources;

pub use crate::issue_trackers::triage::TriageAction;
use crate::issue_trackers::{
    JiraIssueAction, JiraQueueRun, TrackerService, jira_action_admitted, list_connections_impl,
    list_issues_admitted, open_issue_admitted, preview_admitted, put_binding_admitted,
    put_binding_impl,
};

mod cache;
pub(crate) use cache::drop_cached_provider_issue;
pub use cache::{
    IssueMarks, RefreshedIssuePage, cached_provider_issue_page, post_provider_issue_comment,
    refresh_provider_issue_page,
};

pub const WORK_BRANCH_PREFIX: &str = "issue/";
const WORK_SLUG_LIMIT: usize = 48;
const WORK_SLUG_FALLBACK: &str = "work";
const SLUG_SEPARATOR: char = '-';
const COMBINING_MARKS: std::ops::RangeInclusive<char> = '\u{300}'..='\u{36f}';
const COMBINING_DIAERESIS: char = '\u{308}';
const TRANSLITERATIONS: [(&str, &str); 22] = [
    ("ä", "ae"),
    ("ö", "oe"),
    ("ü", "ue"),
    ("ß", "ss"),
    ("æ", "ae"),
    ("œ", "oe"),
    ("àáâãåāăą", "a"),
    ("çćč", "c"),
    ("ďđ", "d"),
    ("èéêëēėęě", "e"),
    ("ğ", "g"),
    ("ìíîïīįı", "i"),
    ("łĺľ", "l"),
    ("ñńň", "n"),
    ("òóôõøōő", "o"),
    ("ŕř", "r"),
    ("śšş", "s"),
    ("ťţ", "t"),
    ("ùúûūůűų", "u"),
    ("ýÿ", "y"),
    ("źżž", "z"),
    ("þ", "th"),
];
const KEY_SEPARATOR: char = '-';
pub const PROVIDER_ISSUE_PREFIX: char = '#';
const INVALID_ISSUE_ID: &str = "issue id is not a tracker key";
const INVALID_PREFIX: &str = "issue prefix is not a tracker key prefix";
const STORAGE_TASK_FAILED: &str = "issue intake storage task failed";
const OPEN_FAILED: &str = "could not open the issue in the browser";

pub type IssueSource = (String, String);
pub type IssueCursor = BTreeMap<IssueSource, u32>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IssueScope {
    #[default]
    Open,
    Assigned,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueListing {
    pub issues: Vec<TrackerIssuePreview>,
    pub connections: Vec<TrackerConnection>,
    pub linked: bool,
    pub failures: Vec<SourceFailure>,
    pub stale: bool,
    pub cursor: IssueCursor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFailure {
    pub connection_id: String,
    pub reason: SourceFailureReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceFailureReason {
    Tracker(TrackerIssueListFailure),
    Read(String),
}

pub struct IssueIntake {
    store: Arc<store::SqlStore>,
    service: TrackerService,
}

struct AdmittedFailure(Error);

impl From<Error> for AdmittedFailure {
    fn from(error: Error) -> Self {
        Self(error)
    }
}

impl From<&Error> for AdmittedFailure {
    fn from(error: &Error) -> Self {
        Self(error.clone())
    }
}

fn valid_key_prefix(prefix: &str) -> bool {
    let mut characters = prefix.chars();
    characters.next().is_some_and(|first| first.is_ascii_uppercase())
        && characters.all(|character| {
            character.is_ascii_uppercase() || character.is_ascii_digit() || character == '_'
        })
}

fn valid_key_number(number: &str) -> bool {
    number.chars().all(|character| character.is_ascii_digit())
        && number.chars().next().is_some_and(|first| first != '0')
}

pub fn key_prefix(input: &str) -> Result<String> {
    let prefix = input.trim().to_ascii_uppercase();
    if valid_key_prefix(&prefix) {
        Ok(prefix)
    } else {
        Err(Error::Validation { reason: INVALID_PREFIX.to_owned() })
    }
}

pub fn work_branch_name(issue_id: &str, summary: &str) -> Result<String> {
    let reference = work_reference(issue_id)?;
    let mut slug = String::new();
    for character in summary.chars().flat_map(char::to_lowercase) {
        if character.is_ascii_alphanumeric() {
            slug.push(character);
        } else if let Some((_, plain)) =
            TRANSLITERATIONS.iter().find(|(letters, _)| letters.contains(character))
        {
            slug.push_str(plain);
        } else if character == COMBINING_DIAERESIS && slug.ends_with(['a', 'o', 'u']) {
            slug.push('e');
        } else if COMBINING_MARKS.contains(&character) {
            continue;
        } else if !slug.ends_with(SLUG_SEPARATOR) && !slug.is_empty() {
            slug.push(SLUG_SEPARATOR);
        }
    }
    slug.truncate(WORK_SLUG_LIMIT);
    let slug = slug.trim_end_matches(SLUG_SEPARATOR);
    let slug = if slug.is_empty() { WORK_SLUG_FALLBACK } else { slug };
    Ok(format!("{WORK_BRANCH_PREFIX}{reference}{SLUG_SEPARATOR}{slug}"))
}

fn work_reference(issue_id: &str) -> Result<String> {
    let invalid = || Error::Validation { reason: INVALID_ISSUE_ID.to_owned() };
    match issue_id.strip_prefix(PROVIDER_ISSUE_PREFIX) {
        Some(number) => valid_key_number(number).then(|| number.to_owned()).ok_or_else(invalid),
        None => issue_id
            .rsplit_once(KEY_SEPARATOR)
            .filter(|(prefix, number)| valid_key_prefix(prefix) && valid_key_number(number))
            .map(|(prefix, number)| format!("{prefix}{KEY_SEPARATOR}{number}"))
            .ok_or_else(invalid),
    }
}

pub async fn read_tracker_bindings(
    intake: &IssueIntake,
    repo_path: &str,
    sources: IssuePrefixSources,
) -> Result<Vec<RepositoryTrackerBinding>> {
    let store = Arc::clone(&intake.store);
    let repo_path = repo_path.to_owned();
    tokio::task::spawn_blocking(move || {
        crate::issue_trackers::bindings_from_sources(&store, &repo_path, &sources)
    })
    .await
    .map_err(|_| Error::Validation { reason: STORAGE_TASK_FAILED.to_owned() })?
}

fn sources(
    configured: &[RepositoryTrackerBinding],
    cursor: &IssueCursor,
) -> Vec<(IssueSource, u32)> {
    if cursor.is_empty() {
        return configured
            .iter()
            .flat_map(|binding| {
                binding
                    .prefixes
                    .iter()
                    .map(|prefix| ((binding.connection_id.clone(), prefix.clone()), 0))
            })
            .collect();
    }
    cursor.iter().map(|(source, offset)| (source.clone(), *offset)).collect()
}

impl IssueIntake {
    pub fn new(store: Arc<store::SqlStore>) -> Self {
        Self::with_tracker_service(Arc::clone(&store), TrackerService::new(store))
    }

    pub fn with_tracker_service(store: Arc<store::SqlStore>, service: TrackerService) -> Self {
        Self { service, store }
    }

    pub async fn triage_connections(&self) -> Result<Vec<TrackerConnection>> {
        let mut connections = list_connections_impl(&self.service).await?;
        connections.retain(|connection| connection.source == shared_types::TrackerSource::Jira);
        Ok(connections)
    }

    pub async fn triage(
        &self,
        connection: TrackerConnection,
        action: TriageAction,
    ) -> Result<Vec<store::jira_triage::Snapshot>> {
        self.service.triage(connection, action).await
    }

    pub async fn jira_queue(
        &self,
        connection: TrackerConnection,
        action: JiraQueueAction,
    ) -> Result<JiraQueueRun> {
        self.service.jira_queue(connection, action).await
    }

    pub async fn jira_attachment(
        &self,
        connection: TrackerConnection,
        id: String,
        limit: usize,
    ) -> Result<Vec<u8>> {
        self.service.jira_attachment(connection, id, limit).await
    }

    pub async fn attachment_image(
        &self,
        connection_id: &str,
        issue_id: &str,
        name: &str,
    ) -> Result<Vec<u8>> {
        self.service.attachment_image(connection_id, issue_id, name).await
    }

    pub async fn list(
        &self,
        repo_path: &str,
        scope: IssueScope,
        cursor: &IssueCursor,
        configured: Vec<RepositoryTrackerBinding>,
    ) -> Result<IssueListing> {
        self.list_window(repo_path, scope, cursor, configured, &IssueCursor::new()).await
    }

    pub async fn list_window(
        &self,
        repo_path: &str,
        scope: IssueScope,
        cursor: &IssueCursor,
        configured: Vec<RepositoryTrackerBinding>,
        depth: &IssueCursor,
    ) -> Result<IssueListing> {
        self.read_listing(repo_path, scope, cursor, configured, Some(depth)).await
    }

    pub async fn cached_list(
        &self,
        repo_path: &str,
        scope: IssueScope,
        cursor: &IssueCursor,
        configured: Vec<RepositoryTrackerBinding>,
    ) -> Result<Option<IssueListing>> {
        let listing = self.read_listing(repo_path, scope, cursor, configured, None).await?;
        Ok(listing.stale.then_some(listing))
    }

    async fn list_source(
        &self,
        repo_path: &str,
        scope: IssueScope,
        (connection_id, prefix): IssueSource,
        offset: u32,
        configured: Vec<RepositoryTrackerBinding>,
    ) -> Result<TrackerIssueListOutcome> {
        let admitted =
            move |_: Arc<store::SqlStore>, _: String| async move { Ok::<_, Error>(configured) };
        let repository = repo_path.to_owned();
        let query = match scope {
            IssueScope::Open => TrackerIssueQuery::Open,
            IssueScope::Assigned => TrackerIssueQuery::Assigned,
        };
        list_issues_admitted(
            &self.service,
            repository,
            connection_id,
            prefix,
            offset,
            query,
            admitted,
        )
        .await
    }

    pub async fn open(
        &self,
        repo_path: &str,
        connection_id: &str,
        issue_id: &str,
        configured: Vec<RepositoryTrackerBinding>,
    ) -> Result<()> {
        open_issue_admitted(
            &self.service,
            repo_path.to_owned(),
            connection_id.to_owned(),
            issue_id.to_owned(),
            move |_, _| async move { Ok::<_, Error>(configured) },
            |url| {
                crate::browser::open(&url).map_err(|error| Error::Validation {
                    reason: format!("{OPEN_FAILED}: {error}"),
                })
            },
        )
        .await
    }

    pub async fn preview(
        &self,
        repo_path: &str,
        connection_id: &str,
        issue_id: &str,
        configured: Vec<RepositoryTrackerBinding>,
    ) -> Result<TrackerIssueOutcome> {
        preview_admitted(
            &self.service,
            repo_path.to_owned(),
            connection_id.to_owned(),
            issue_id.to_owned(),
            move |_, _| async move { Ok::<_, AdmittedFailure>(configured) },
        )
        .await
        .map_err(|AdmittedFailure(error)| error)
    }

    pub async fn jira(
        &self,
        repo_path: &str,
        connection_id: &str,
        issue_id: &str,
        action: JiraIssueAction,
        configured: Vec<RepositoryTrackerBinding>,
    ) -> Result<Vec<IssueTransition>> {
        jira_action_admitted(
            &self.service,
            repo_path.to_owned(),
            connection_id.to_owned(),
            issue_id.to_owned(),
            action,
            move |_, _| async move { Ok::<_, Error>(configured) },
        )
        .await
    }

    pub async fn link(&self, repo_path: &str, connection_id: &str, prefix: &str) -> Result<()> {
        let prefix = key_prefix(prefix)?;
        let binding = RepositoryTrackerBinding {
            repository_path: repo_path.to_owned(),
            connection_id: connection_id.to_owned(),
            prefixes: vec![prefix],
        };
        put_binding_admitted(&self.service, binding, |store, binding| async move {
            tokio::task::spawn_blocking(move || put_binding_impl(&store, &binding))
                .await
                .map_err(|_| Error::Validation { reason: STORAGE_TASK_FAILED.to_owned() })?
        })
        .await
    }
}

impl IssueListing {
    fn absorb(&mut self, source: IssueSource, outcome: TrackerIssueListOutcome) {
        match outcome {
            TrackerIssueListOutcome::Fresh { issues, lookup_failures, next_offset, .. } => {
                self.take_page(source, issues, next_offset);
                self.take_lookup_failures(lookup_failures);
            }
            TrackerIssueListOutcome::Stale { issues, lookup_failures, next_offset, .. } => {
                self.stale = true;
                self.take_page(source, issues, next_offset);
                self.take_lookup_failures(lookup_failures);
            }
            TrackerIssueListOutcome::Unavailable { reason, lookup_failures } => {
                self.failures.push(SourceFailure {
                    connection_id: source.0,
                    reason: SourceFailureReason::Tracker(reason),
                });
                self.take_lookup_failures(lookup_failures);
            }
            TrackerIssueListOutcome::MissingMapping { lookup_failures } => {
                self.take_lookup_failures(lookup_failures);
            }
        }
    }

    fn take_lookup_failures(&mut self, failures: Vec<TrackerProjectLookupFailure>) {
        self.failures.extend(failures.into_iter().map(|failure| SourceFailure {
            connection_id: failure.connection_id,
            reason: SourceFailureReason::Tracker(failure.reason),
        }));
    }

    fn take_page(
        &mut self,
        source: IssueSource,
        issues: Vec<TrackerIssuePreview>,
        next_offset: Option<u32>,
    ) {
        self.issues.extend(issues);
        if let Some(offset) = next_offset {
            self.cursor.insert(source, offset);
        }
    }
}
