use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::recover_lock;
use providers::contract::auth::ApiToken;
use providers::issue_tracker::{
    self, OsTrackerCredentialStore, PreviewCache, PreviewFetcher, PreviewGeneration,
    SystemTrackerHttpClient, TrackerAssets, TrackerClient, TrackerCredentialStore,
    TrackerHttpClient, TrackerIssueFetch, TrackerIssueQuery, TrackerTrustRoots,
    ValidatedTrackerConnection,
};
use providers::jira::{JiraClient, JiraCredential, JiraSearchCursor, OsJiraCredentialStore};
use shared_errors::{Error, JobCancellationCause};
use shared_types::{
    BranchRef, IssueTransition, MAX_REPOSITORY_ISSUE_PREFIXES, NewTrackerIssue, RefKind,
    RepositoryTrackerBinding, RepositoryTrackerBindingsOutcome, TrackerConnection,
    TrackerFieldUpdate, TrackerIssueListFailure, TrackerIssueListOutcome, TrackerIssueOutcome,
    TrackerIssuePreview, TrackerLinkType, TrackerProject, TrackerProjectLookupFailure,
    TrackerSource,
};
use tokio::sync::{Mutex, watch};
use workspace_runtime::reads::IssuePrefixSources;
pub use workspace_runtime::reads::MAX_ISSUE_PREFIX_REFS;

mod jira_queue;
pub use jira_queue::JiraQueueRun;
pub(crate) mod triage;

const PREFIX_NOT_CONFIGURED: &str = "issue prefix is not configured for this repository";
const CONNECTION_NOT_CONFIGURED: &str = "issue tracker connection is not configured";
const STORAGE_TASK_FAILED: &str = "issue tracker storage task failed";
const INVALID_ISSUE_KEY: &str = "invalid issue key";
pub const PREFIX_UNBOUND: &str = "no tracker is linked to this ticket prefix";
const TRACKER_CONNECTIONS_TABLE: &str = "issue tracker connections";
const JIRA_TRACKER_NAME: &str = "Jira";
const COMMENT_VERB: &str = "comments";
const FIELDS_VERB: &str = "field updates";
const WORK_VERB: &str = "work logging";
const LINK_VERB: &str = "issue links";
const CREATE_VERB: &str = "issue creation";
const JIRA_CONNECTION_REQUIRED: &str = "connection is not Jira Cloud";
const JIRA_LIST_FILTER: &str = "AND statusCategory != Done ORDER BY updated DESC";
const CONNECTION_ORIGIN_CHANGED: &str = "remove the connection before changing its base URL";
const CONNECTION_ORIGIN_MISMATCH: &str = "issue tracker connection origin does not match";
const CONNECTION_ALREADY_SAVED: &str = "issue tracker connection was saved after setup failed";
const TRACKER_PROVIDER: &str = "YouTrack";
const ISSUE_IMAGES_SIGN_IN: &str = "sign in to view issue images";
const ISSUE_LIST_CACHE_CAPACITY: usize = 128;
const ISSUE_LIST_CACHE_AGE_SECONDS: u64 = 86_400;
const ISSUE_LIST_CLOCK_FAILED: &str = "issue tracker clock is unavailable";
const ISSUE_LIST_REQUEST_VERSION_EXHAUSTED: &str =
    "issue tracker list request version is exhausted";
const PROJECT_FAILURE_RETRY_SECONDS: u64 = 30;
const UNKNOWN_PROJECTS: &str = "the tracker has no such projects";
const PROJECT_LIST_INVALIDATED: &str = "issue tracker project list request was invalidated";
const PROJECT_LIST_RETRY_LIMIT: u32 = 1;
const PROJECT_LIST_QUERY_KEY: &str = "issue-tracker-project-list";
pub const PROJECT_LIST_CACHE_CAPACITY: usize = 128;
const PROJECT_LIST_CACHE_AGE_SECONDS: u64 = 10 * 60;
const ISSUE_PREFIX_COMMIT_WINDOW: usize = git_engine::MAX_COMMIT_GRAPH_NODES;
const MAX_PREFIX_BYTES: usize = 16;
const MAX_ISSUE_DIGITS: usize = 10;
pub const MAX_ISSUE_PREFIX_SCAN_BYTES: usize = 65_536;
pub const MAX_DETECTED_ISSUE_PREFIXES: usize = 256;
pub const PREVIEW_REQUEST_CAPACITY: usize = 64;
const PREVIEW_REQUEST_ID_CAPACITY: usize = 64;
const PREVIEW_BINDING_MEMO_CAPACITY: usize = 128;
const PREVIEW_BINDING_REVISION_EXHAUSTED: &str = "issue preview binding revision exhausted";

pub type JiraPreviewFactory =
    dyn Fn(&TrackerConnection, JiraCredential) -> Result<JiraClient, Error> + Send + Sync;

pub type IssueListKey = (String, String, String, String, TrackerIssueQuery, u32);
type PreviewClients = HashMap<String, PreviewClientEntry>;

struct PreviewClientEntry {
    generation: u64,
    source: TrackerSource,
    base_url: String,
    fingerprint: Option<[u8; 32]>,
    client: Option<Arc<dyn PreviewFetcher>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PreviewVersion {
    stored: store::TrackerPreviewVersion,
    credential: Option<u64>,
}

struct PreviewContext {
    version: PreviewVersion,
    generation: PreviewGeneration,
}

enum PreviewCredential {
    Jira(JiraCredential),
    YouTrack(ApiToken),
}

impl PreviewCredential {
    fn fingerprint(&self) -> [u8; 32] {
        match self {
            Self::Jira(credential) => credential.fingerprint(),
            Self::YouTrack(token) => issue_tracker::credential_fingerprint(token),
        }
    }
}

pub fn matched_projects(
    prefixes: impl IntoIterator<Item = String>,
    projects: &HashSet<String>,
) -> Vec<String> {
    prefixes
        .into_iter()
        .filter(|prefix| projects.contains(prefix))
        .take(MAX_REPOSITORY_ISSUE_PREFIXES)
        .collect()
}

#[derive(Clone)]
pub struct CachedIssueList {
    pub issues: Vec<TrackerIssuePreview>,
    pub next_offset: Option<u32>,
    pub jira_cursor: Option<Box<JiraSearchCursor>>,
    pub fetched_at_millis: u64,
    pub fetched_at: Instant,
    pub request_version: u64,
}

#[derive(Default)]
struct IssueListCacheState {
    entries: HashMap<IssueListKey, CachedIssueList>,
    generations: HashMap<String, u64>,
}

pub enum IssueListInsert {
    Inserted,
    NewerEntry(CachedIssueList),
    Invalidated,
}

#[derive(Default)]
pub struct IssueListCache {
    state: Mutex<IssueListCacheState>,
    request_version: AtomicU64,
}

impl IssueListCache {
    async fn jira_cursor(&self, key: &IssueListKey, generation: u64) -> Option<JiraSearchCursor> {
        let previous = key.5.checked_sub(issue_tracker::ISSUE_PAGE_SIZE as u32)?;
        let mut predecessor = key.clone();
        predecessor.5 = previous;
        let state = self.state.lock().await;
        if state.generations.get(&key.1).copied() != Some(generation) {
            return None;
        }
        let page = state.entries.get(&predecessor)?;
        if page.next_offset != Some(key.5)
            || page.fetched_at.elapsed().as_secs() > ISSUE_LIST_CACHE_AGE_SECONDS
        {
            return None;
        }
        page.jira_cursor.as_deref().cloned()
    }

    pub async fn generation(&self, connection_id: &str) -> Option<u64> {
        self.state.lock().await.generations.get(connection_id).copied()
    }

    pub async fn begin_request(&self, connection_id: &str) -> Result<u64, Error> {
        let mut state = self.state.lock().await;
        if let Some(generation) = state.generations.get(connection_id) {
            return Ok(*generation);
        }
        let generation = self.next_request_version()?;
        state.generations.insert(connection_id.to_owned(), generation);
        Ok(generation)
    }

    pub fn next_request_version(&self) -> Result<u64, Error> {
        self.request_version
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |version| version.checked_add(1))
            .map(|version| version + 1)
            .map_err(|_| invalid(ISSUE_LIST_REQUEST_VERSION_EXHAUSTED))
    }

    pub async fn invalidate_connection(&self, connection_id: &str) -> Result<(), Error> {
        let mut state = self.state.lock().await;
        state.generations.remove(connection_id);
        state.entries.retain(|key, _| key.1 != connection_id);
        Ok(())
    }

    pub async fn insert_if_current(
        &self,
        key: IssueListKey,
        connection_id: &str,
        generation: u64,
        cached: CachedIssueList,
    ) -> IssueListInsert {
        let mut state = self.state.lock().await;
        if state.generations.get(connection_id).copied() != Some(generation) {
            return IssueListInsert::Invalidated;
        }
        if let Some(existing) = state.entries.get(&key)
            && existing.request_version > cached.request_version
        {
            return IssueListInsert::NewerEntry(existing.clone());
        }
        if state.entries.len() >= ISSUE_LIST_CACHE_CAPACITY && !state.entries.contains_key(&key) {
            let oldest = state
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.fetched_at)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                state.entries.remove(&oldest);
            }
        }
        state.entries.insert(key, cached);
        IssueListInsert::Inserted
    }

    pub async fn remove_if_current(
        &self,
        key: &IssueListKey,
        connection_id: &str,
        generation: u64,
        request_version: u64,
    ) {
        let mut state = self.state.lock().await;
        if state.generations.get(connection_id).copied() != Some(generation) {
            return;
        }
        if state.entries.get(key).is_some_and(|entry| entry.request_version > request_version) {
            return;
        }
        state.entries.remove(key);
    }

    pub async fn get(&self, key: &IssueListKey) -> Option<CachedIssueList> {
        self.state.lock().await.entries.get(key).cloned()
    }
}

pub enum TrackerPersistence {
    Connected(TrackerConnection),
    Partial {
        connection: TrackerConnection,
        previously_configured: bool,
        metadata_error: Box<Error>,
        cleanup_error: Option<Box<Error>>,
    },
}

pub fn persist_connected_tracker(
    connection: TrackerConnection,
    previously_configured: bool,
    persist: impl FnOnce() -> Result<(), Error>,
    cleanup: impl FnOnce() -> Result<(), Error>,
) -> Result<TrackerPersistence, Error> {
    match persist() {
        Ok(()) => Ok(TrackerPersistence::Connected(connection)),
        Err(metadata_error) if previously_configured => Ok(TrackerPersistence::Partial {
            connection,
            previously_configured,
            metadata_error: Box::new(metadata_error),
            cleanup_error: None,
        }),
        Err(metadata_error) => match cleanup() {
            Ok(()) => Err(metadata_error),
            Err(cleanup_error) => Ok(TrackerPersistence::Partial {
                connection,
                previously_configured,
                metadata_error: Box::new(metadata_error),
                cleanup_error: Some(Box::new(cleanup_error)),
            }),
        },
    }
}

struct CachedProjectList {
    result: Result<HashSet<String>, TrackerIssueListFailure>,
    fetched_at: Instant,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProjectListVersion {
    source: TrackerSource,
    base_url: String,
    credential_fingerprint: Option<[u8; 32]>,
}

impl ProjectListVersion {
    pub fn new(
        source: TrackerSource,
        base_url: &str,
        credential_fingerprint: Option<[u8; 32]>,
    ) -> Self {
        Self { source, base_url: base_url.to_owned(), credential_fingerprint }
    }
}

pub struct ProjectListCache {
    state: Mutex<ProjectListCacheState>,
    access_sequence: AtomicU64,
}

#[derive(Default)]
struct ProjectListCacheState {
    entries: HashMap<String, ProjectListCacheEntry>,
    in_flight: HashMap<String, Vec<Weak<ProjectListCacheValue>>>,
}

struct ProjectListCacheValue {
    cached: Mutex<Option<CachedProjectList>>,
    explicitly_invalidated: AtomicBool,
}

struct ProjectListCacheEntry {
    value: Arc<ProjectListCacheValue>,
    version: ProjectListVersion,
    last_accessed: u64,
    expires_at: Option<Instant>,
}

impl ProjectListCache {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(ProjectListCacheState::default()),
            access_sequence: AtomicU64::new(0),
        }
    }

    pub async fn get_or_fetch<F, Fut>(
        &self,
        connection_id: &str,
        version: &ProjectListVersion,
        pending: &[String],
        refresh_on_miss: bool,
        fetch: F,
    ) -> Result<Result<HashSet<String>, TrackerIssueListFailure>, Error>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Result<HashSet<String>, TrackerIssueListFailure>, Error>>,
    {
        loop {
            let entry = {
                let mut state = self.state.lock().await;
                let now = Instant::now();
                let access_sequence = self.access_sequence.fetch_add(1, Ordering::Relaxed);
                state
                    .entries
                    .retain(|_, entry| entry.expires_at.is_none_or(|expires_at| expires_at > now));
                if state.entries.get(connection_id).is_some_and(|entry| &entry.version != version) {
                    state.invalidate(connection_id);
                }
                let lists = &mut state.entries;
                if let Some(entry) = lists.get_mut(connection_id) {
                    entry.last_accessed = access_sequence;
                    Arc::clone(&entry.value)
                } else {
                    if lists.len() >= PROJECT_LIST_CACHE_CAPACITY {
                        let least_recently_used = lists
                            .iter()
                            .min_by_key(|(_, entry)| entry.last_accessed)
                            .map(|(id, _)| id.clone());
                        if let Some(connection_id) = least_recently_used {
                            lists.remove(&connection_id);
                        }
                    }
                    let value = Arc::new(ProjectListCacheValue {
                        cached: Mutex::new(None),
                        explicitly_invalidated: AtomicBool::new(false),
                    });
                    lists.insert(
                        connection_id.to_owned(),
                        ProjectListCacheEntry {
                            value: Arc::clone(&value),
                            version: version.clone(),
                            last_accessed: access_sequence,
                            expires_at: None,
                        },
                    );
                    value
                }
            };
            let mut cached_entry = entry.cached.lock().await;
            let mut state = self.state.lock().await;
            let lists = &mut state.entries;
            let current =
                lists.get(connection_id).is_some_and(|value| Arc::ptr_eq(&value.value, &entry));
            if !current {
                if entry.explicitly_invalidated.load(Ordering::SeqCst) {
                    return Err(project_list_invalidated());
                }
                continue;
            }
            if let Some(cached) = cached_entry.as_ref() {
                let age = cached.fetched_at.elapsed().as_secs();
                let reusable = match &cached.result {
                    Ok(projects) => {
                        age < PROJECT_LIST_CACHE_AGE_SECONDS
                            && (!refresh_on_miss
                                || pending.iter().all(|prefix| projects.contains(prefix)))
                    }
                    Err(_) => age < PROJECT_FAILURE_RETRY_SECONDS,
                };
                if reusable {
                    return Ok(cached.result.clone());
                }
            }
            let active = state.in_flight.entry(connection_id.to_owned()).or_default();
            active.retain(|value| value.strong_count() > 0);
            active.push(Arc::downgrade(&entry));
            drop(state);
            let fetched = fetch().await;
            let fetched_at = Instant::now();
            let mut state = self.state.lock().await;
            let remove_active = if let Some(active) = state.in_flight.get_mut(connection_id) {
                active.retain(|value| {
                    value.upgrade().is_some_and(|value| !Arc::ptr_eq(&value, &entry))
                });
                active.is_empty()
            } else {
                false
            };
            if remove_active {
                state.in_flight.remove(connection_id);
            }
            let lists = &mut state.entries;
            let fetched = fetched?;
            let Some(cache_entry) = lists.get_mut(connection_id) else {
                return if entry.explicitly_invalidated.load(Ordering::SeqCst) {
                    Err(project_list_invalidated())
                } else {
                    Ok(fetched)
                };
            };
            if !Arc::ptr_eq(&cache_entry.value, &entry) {
                return if entry.explicitly_invalidated.load(Ordering::SeqCst) {
                    Err(project_list_invalidated())
                } else {
                    Ok(fetched)
                };
            }
            let cache_age = match &fetched {
                Ok(_) => PROJECT_LIST_CACHE_AGE_SECONDS,
                Err(_) => PROJECT_FAILURE_RETRY_SECONDS,
            };
            *cached_entry = Some(CachedProjectList { result: fetched.clone(), fetched_at });
            cache_entry.expires_at = Some(fetched_at + Duration::from_secs(cache_age));
            return Ok(fetched);
        }
    }

    pub async fn invalidate(&self, connection_id: &str) {
        let mut state = self.state.lock().await;
        state.invalidate(connection_id);
    }

    async fn invalidate_if_version_changed(
        &self,
        connection_id: &str,
        version: &ProjectListVersion,
    ) {
        let mut state = self.state.lock().await;
        if state.entries.get(connection_id).is_some_and(|entry| &entry.version != version) {
            state.invalidate(connection_id);
        }
    }

    pub async fn invalidate_all<'a>(&self, connection_ids: impl IntoIterator<Item = &'a str>) {
        let mut state = self.state.lock().await;
        for connection_id in connection_ids {
            state.invalidate(connection_id);
        }
    }
}

impl ProjectListCacheState {
    fn invalidate(&mut self, connection_id: &str) {
        if let Some(entry) = self.entries.remove(connection_id) {
            entry.value.explicitly_invalidated.store(true, Ordering::SeqCst);
        }
        if let Some(active) = self.in_flight.remove(connection_id) {
            for value in active.into_iter().filter_map(|value| value.upgrade()) {
                value.explicitly_invalidated.store(true, Ordering::SeqCst);
            }
        }
    }
}

impl Default for ProjectListCache {
    fn default() -> Self {
        Self::new()
    }
}

pub struct TrackerService {
    store: Arc<store::SqlStore>,
    credentials: Arc<dyn TrackerCredentialStore>,
    http: Arc<dyn TrackerHttpClient>,
    edits: Mutex<()>,
    cache: PreviewCache,
    preview_clients: Mutex<PreviewClients>,
    preview_bindings: Mutex<PreviewBindings>,
    preview_versions: Mutex<HashMap<String, PreviewVersion>>,
    jira_preview_factory: Arc<JiraPreviewFactory>,
    jira_credentials: Arc<OsJiraCredentialStore>,
    preview_requests: StdMutex<PreviewRequests>,
    issue_lists: IssueListCache,
    project_lists: ProjectListCache,
    assets: Arc<TrackerAssets>,
}

#[derive(Clone)]
struct PreviewBinding {
    connection: TrackerConnection,
    prefixes: HashSet<String>,
}

struct PreviewBindingMemoEntry {
    generation: u64,
    binding: PreviewBinding,
}

#[derive(Default)]
struct PreviewBindings {
    revision: u64,
    entries: HashMap<(String, String), PreviewBindingMemoEntry>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreviewRead {
    Hover,
    Refresh,
    Detail,
}

struct PreviewRequestGuard<'a> {
    service: &'a TrackerService,
    request_id: String,
}

#[derive(Default)]
struct PreviewRequests {
    active: HashMap<String, watch::Sender<bool>>,
    cancelled: VecDeque<String>,
}

fn validate_preview_request_id(request_id: &str) -> Result<(), Error> {
    if request_id.is_empty()
        || request_id.len() > PREVIEW_REQUEST_ID_CAPACITY
        || !request_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(invalid("invalid issue preview request id"));
    }
    Ok(())
}

impl Drop for PreviewRequestGuard<'_> {
    fn drop(&mut self) {
        let mut requests = recover_lock(&self.service.preview_requests);
        let _ = requests.active.remove(&self.request_id);
    }
}

impl TrackerService {
    fn begin_preview_request(
        &self,
        request_id: &str,
    ) -> Result<(PreviewRequestGuard<'_>, watch::Receiver<bool>), Error> {
        validate_preview_request_id(request_id)?;
        let mut requests = self
            .preview_requests
            .lock()
            .map_err(|_| invalid("issue preview requests unavailable"))?;
        if let Some(index) = requests.cancelled.iter().position(|id| id == request_id) {
            requests
                .cancelled
                .remove(index)
                .ok_or_else(|| invalid("issue preview cancellation state invalid"))?;
            return Err(invalid("issue preview request cancelled"));
        }
        if requests.active.contains_key(request_id) {
            return Err(invalid("issue preview request duplicated"));
        }
        if requests.active.len() >= PREVIEW_REQUEST_CAPACITY {
            return Err(invalid("issue preview requests full"));
        }
        let (sender, receiver) = watch::channel(false);
        requests.active.insert(request_id.to_owned(), sender);
        Ok((PreviewRequestGuard { service: self, request_id: request_id.to_owned() }, receiver))
    }

    pub fn cancel_preview_request(&self, request_id: &str) -> Result<(), Error> {
        validate_preview_request_id(request_id)?;
        self.cache.cancel_refresh_request(request_id)?;
        let mut requests = self
            .preview_requests
            .lock()
            .map_err(|_| invalid("issue preview requests unavailable"))?;
        if let Some(sender) = requests.active.get(request_id) {
            sender.send_replace(true);
        } else if !requests.cancelled.iter().any(|id| id == request_id) {
            if requests.cancelled.len() >= PREVIEW_REQUEST_CAPACITY {
                requests
                    .cancelled
                    .pop_front()
                    .ok_or_else(|| invalid("issue preview cancellation state invalid"))?;
            }
            requests.cancelled.push_back(request_id.to_owned());
        }
        Ok(())
    }

    pub fn new(store: Arc<store::SqlStore>) -> Self {
        Self::with_dependencies(
            store,
            Arc::new(OsTrackerCredentialStore),
            Arc::new(SystemTrackerHttpClient),
        )
    }

    pub fn with_dependencies(
        store: Arc<store::SqlStore>,
        credentials: Arc<dyn TrackerCredentialStore>,
        http: Arc<dyn TrackerHttpClient>,
    ) -> Self {
        Self::with_jira_preview_dependencies(
            store,
            credentials,
            http,
            Arc::new(OsJiraCredentialStore::default()),
            Arc::new(|connection, credential| {
                JiraClient::new(ValidatedTrackerConnection::new(connection)?, credential)
            }),
        )
    }

    pub fn with_jira_preview_dependencies(
        store: Arc<store::SqlStore>,
        credentials: Arc<dyn TrackerCredentialStore>,
        http: Arc<dyn TrackerHttpClient>,
        jira_credentials: Arc<OsJiraCredentialStore>,
        jira_preview_factory: Arc<JiraPreviewFactory>,
    ) -> Self {
        Self {
            store,
            credentials,
            http,
            edits: Mutex::new(()),
            cache: PreviewCache::default(),
            preview_clients: Mutex::new(HashMap::new()),
            preview_bindings: Mutex::new(PreviewBindings::default()),
            preview_versions: Mutex::new(HashMap::new()),
            jira_preview_factory,
            jira_credentials,
            preview_requests: StdMutex::new(PreviewRequests::default()),
            issue_lists: IssueListCache::default(),
            project_lists: ProjectListCache::new(),
            assets: Arc::new(TrackerAssets::default()),
        }
    }

    pub fn store(&self) -> Arc<store::SqlStore> {
        Arc::clone(&self.store)
    }

    fn trust_roots(&self) -> Result<TrackerTrustRoots, Error> {
        let certificates: BTreeSet<Vec<u8>> = store::list_provider_profiles(&self.store)?
            .profiles
            .into_iter()
            .filter_map(|profile| profile.trusted_root_pem)
            .map(String::into_bytes)
            .collect();
        TrackerTrustRoots::from_pem(certificates.into_iter().collect())
    }

    async fn begin_credential_update(
        &self,
        connection_id: &str,
    ) -> Result<Arc<store::TrackerCredentialUpdate>, Error> {
        let store = Arc::clone(&self.store);
        let id = connection_id.to_owned();
        blocking_store(move || store::begin_tracker_credential_update(&store, &id))
            .await
            .map(Arc::new)
    }

    async fn invalidate_connection(&self, connection_id: &str) -> Result<(), Error> {
        self.invalidate_bindings(connection_id).await?;
        self.preview_clients.lock().await.remove(connection_id);
        self.assets.invalidate_connection(connection_id)?;
        Ok(())
    }

    async fn invalidate_bindings(&self, connection_id: &str) -> Result<(), Error> {
        self.cache.invalidate_connection(connection_id)?;
        self.preview_bindings.lock().await.entries.retain(|key, _| key.1 != connection_id);
        self.issue_lists.invalidate_connection(connection_id).await?;
        self.project_lists.invalidate(connection_id).await;
        Ok(())
    }

    async fn preview_version(&self, connection_id: &str) -> Result<Option<PreviewVersion>, Error> {
        let store = Arc::clone(&self.store);
        let id = connection_id.to_owned();
        let observed = blocking_store(move || {
            let Some(version) = store::tracker_preview_version(&store, &id)? else {
                return Ok(None);
            };
            let connection = store::get_tracker_connection(&store, &id)?;
            if store::tracker_preview_version(&store, &id)? != Some(version) {
                return Ok(None);
            }
            Ok(Some((version, connection)))
        })
        .await?;
        let Some((stored, connection)) = observed else { return Ok(None) };
        let credential = match connection {
            Some(connection) => {
                let validated = ValidatedTrackerConnection::new(&connection)?;
                let revision = match connection.source {
                    TrackerSource::YouTrack => self.credentials.mutation_revision(&validated)?,
                    TrackerSource::Jira => self.jira_credentials.mutation_revision(&validated)?,
                };
                let Some(revision) = revision else { return Ok(None) };
                Some(revision)
            }
            None => None,
        };
        Ok(Some(PreviewVersion { stored, credential }))
    }

    async fn preview_context(&self, connection_id: &str) -> Result<Option<PreviewContext>, Error> {
        let mut versions = self.preview_versions.lock().await;
        let Some(version) = self.preview_version(connection_id).await? else {
            self.invalidate_connection(connection_id).await?;
            versions.remove(connection_id);
            return Ok(None);
        };
        if versions.get(connection_id) != Some(&version) {
            self.invalidate_connection(connection_id).await?;
            if versions.len() >= issue_tracker::PREVIEW_CONNECTION_CAPACITY
                && !versions.contains_key(connection_id)
            {
                let oldest = versions
                    .keys()
                    .next()
                    .cloned()
                    .ok_or_else(|| invalid("issue preview version state invalid"))?;
                versions.remove(&oldest);
                self.invalidate_connection(&oldest).await?;
            }
            versions.insert(connection_id.to_owned(), version);
        }
        Ok(Some(PreviewContext { version, generation: self.cache.snapshot(connection_id)? }))
    }

    async fn preview_is_current(
        &self,
        connection_id: &str,
        context: &PreviewContext,
    ) -> Result<bool, Error> {
        if self.preview_version(connection_id).await? == Some(context.version)
            && self.cache.snapshot(connection_id)?.number() == context.generation.number()
        {
            return Ok(true);
        }
        let mut versions = self.preview_versions.lock().await;
        if versions.get(connection_id) == Some(&context.version) {
            self.invalidate_connection(connection_id).await?;
            versions.remove(connection_id);
        }
        Ok(false)
    }

    fn client(&self, connection: &TrackerConnection) -> Result<Option<TrackerClient>, Error> {
        if connection.source == TrackerSource::Jira {
            return Ok(None);
        }
        let validated = ValidatedTrackerConnection::new(connection)?;
        self.credentials
            .load(&validated)?
            .map(|token| {
                self.http
                    .client(validated, token)?
                    .trusting(self.trust_roots()?)?
                    .with_assets(Arc::clone(&self.assets))
            })
            .transpose()
    }

    async fn preview_client(
        &self,
        connection: &TrackerConnection,
        context: &PreviewContext,
    ) -> Result<Option<Arc<dyn PreviewFetcher>>, Error> {
        let generation = &context.generation;
        let validated = ValidatedTrackerConnection::new(connection)?;
        let canonical = validated.connection().clone();
        {
            let clients = self.preview_clients.lock().await;
            if let Some(entry) = clients.get(&canonical.connection_id)
                && entry.generation == generation.number()
                && entry.source == canonical.source
                && entry.base_url == canonical.base_url
            {
                return Ok(entry.client.clone());
            }
        }
        let credential = match canonical.source {
            TrackerSource::YouTrack => {
                self.credentials.load(&validated)?.map(PreviewCredential::YouTrack)
            }
            TrackerSource::Jira => {
                self.jira_credentials.load(&validated)?.map(PreviewCredential::Jira)
            }
        };
        let fingerprint = credential.as_ref().map(PreviewCredential::fingerprint);
        if !self.preview_is_current(&canonical.connection_id, context).await? {
            return Ok(None);
        }
        let mut clients = self.preview_clients.lock().await;
        if let Some(entry) = clients.get(&canonical.connection_id)
            && entry.generation == generation.number()
            && entry.source == canonical.source
            && entry.base_url == canonical.base_url
        {
            return Ok(entry.client.clone());
        }
        if let Some(entry) = clients.get(&canonical.connection_id) {
            let same_destination =
                entry.source == canonical.source && entry.base_url == canonical.base_url;
            if !same_destination || entry.fingerprint != fingerprint {
                self.assets.invalidate_connection(&canonical.connection_id)?;
                self.project_lists
                    .invalidate_if_version_changed(
                        &canonical.connection_id,
                        &ProjectListVersion::new(
                            canonical.source,
                            &canonical.base_url,
                            fingerprint,
                        ),
                    )
                    .await;
            }
            clients.remove(&canonical.connection_id);
        }
        let client: Option<Arc<dyn PreviewFetcher>> = match credential {
            Some(PreviewCredential::Jira(credential)) => {
                Some(Arc::new((self.jira_preview_factory)(&canonical, credential)?)
                    as Arc<dyn PreviewFetcher>)
            }
            Some(PreviewCredential::YouTrack(token)) => Some(Arc::new(
                self.http
                    .client(validated, token)?
                    .trusting(self.trust_roots()?)?
                    .with_assets(Arc::clone(&self.assets))?,
            )
                as Arc<dyn PreviewFetcher>),
            None => None,
        };
        if clients.len() >= issue_tracker::PREVIEW_CONNECTION_CAPACITY {
            let old_id = clients
                .keys()
                .next()
                .cloned()
                .ok_or_else(|| invalid("issue preview client state invalid"))?;
            self.cache.invalidate_connection(&old_id)?;
            self.assets.invalidate_connection(&old_id)?;
            clients.remove(&old_id);
        }
        clients.insert(
            canonical.connection_id.clone(),
            PreviewClientEntry {
                generation: generation.number(),
                source: canonical.source,
                base_url: canonical.base_url.clone(),
                fingerprint,
                client: client.clone(),
            },
        );
        Ok(client)
    }

    pub async fn list_projects(
        &self,
        connection_id: &str,
    ) -> Result<Result<Vec<TrackerProject>, TrackerIssueListFailure>, Error> {
        let connection = self
            .connection_for_id(connection_id)
            .await?
            .ok_or_else(|| invalid(CONNECTION_NOT_CONFIGURED))?;
        if connection.source == TrackerSource::Jira {
            let validated = ValidatedTrackerConnection::new(&connection)?;
            return match usable(self.jira_credentials.load(&validated))? {
                Some(credential) => {
                    let client = JiraClient::new(validated, credential)?;
                    Ok(Ok(client.list_projects().await?))
                }
                None => Ok(Err(TrackerIssueListFailure::SignInRequired)),
            };
        }
        match self.client(&connection)? {
            Some(client) => client.list_projects().await,
            None => Ok(Err(TrackerIssueListFailure::SignInRequired)),
        }
    }

    pub async fn verify_detected_bindings(
        &self,
        repo_path: &str,
        candidates: Vec<RepositoryTrackerBinding>,
        refresh_on_miss: bool,
    ) -> Result<RepositoryTrackerBindingsOutcome, Error> {
        for _ in 0..=PROJECT_LIST_RETRY_LIMIT {
            match self.verify_once(repo_path, &candidates, refresh_on_miss).await {
                Err(Error::JobCancelled {
                    cause: JobCancellationCause::SupersededByNewerRequest,
                    ..
                }) => {}
                outcome => return outcome,
            }
        }
        Err(invalid(PROJECT_LIST_INVALIDATED))
    }

    async fn verify_once(
        &self,
        repo_path: &str,
        candidates: &[RepositoryTrackerBinding],
        refresh_on_miss: bool,
    ) -> Result<RepositoryTrackerBindingsOutcome, Error> {
        let store = Arc::clone(&self.store);
        let path = repo_path.to_owned();
        let configured = blocking_store(move || {
            store::get_repository_tracker_bindings(&store, Path::new(&path))
        })
        .await?;
        let mut verified = configured.clone();
        let mut priority: Vec<String> =
            configured.iter().flat_map(|binding| binding.prefixes.iter().cloned()).collect();
        let mut prioritized: HashSet<String> = priority.iter().cloned().collect();
        for candidate in candidates {
            for prefix in &candidate.prefixes {
                if prioritized.insert(prefix.clone()) {
                    priority.push(prefix.clone());
                }
            }
        }
        let mut pending_by_connection = Vec::<(String, Vec<String>)>::new();
        for candidate in candidates {
            let pending = candidate
                .prefixes
                .iter()
                .filter(|prefix| {
                    !configured.iter().any(|binding| binding.prefixes.contains(prefix))
                })
                .cloned();
            if let Some((_, prefixes)) = pending_by_connection
                .iter_mut()
                .find(|(connection_id, _)| connection_id == &candidate.connection_id)
            {
                prefixes.extend(pending);
            } else {
                pending_by_connection.push((candidate.connection_id.clone(), pending.collect()));
            }
        }
        let mut lookup_failures = Vec::new();
        for (connection_id, pending) in pending_by_connection {
            if pending.is_empty() {
                continue;
            }
            let projects = match self.connection_for_id(&connection_id).await? {
                Some(connection) => {
                    let validated = ValidatedTrackerConnection::new(&connection)?;
                    let source = connection.source;
                    let generation = self.cache.snapshot(&connection.connection_id)?;
                    let memoized_fingerprint = self
                        .preview_clients
                        .lock()
                        .await
                        .get(&connection.connection_id)
                        .filter(|entry| {
                            entry.generation == generation.number()
                                && entry.source == connection.source
                                && entry.base_url == connection.base_url
                        })
                        .map(|entry| entry.fingerprint);
                    let credential = match memoized_fingerprint {
                        Some(_) => None,
                        None => Some(match source {
                            TrackerSource::YouTrack => usable(self.credentials.load(&validated))?
                                .map(PreviewCredential::YouTrack),
                            TrackerSource::Jira => usable(self.jira_credentials.load(&validated))?
                                .map(PreviewCredential::Jira),
                        }),
                    };
                    let fingerprint = match memoized_fingerprint {
                        Some(fingerprint) => fingerprint,
                        None => credential
                            .as_ref()
                            .and_then(|credential| credential.as_ref())
                            .map(PreviewCredential::fingerprint),
                    };
                    let version =
                        ProjectListVersion::new(source, &connection.base_url, fingerprint);
                    self.project_lists
                        .get_or_fetch(
                            &connection.connection_id,
                            &version,
                            &pending,
                            refresh_on_miss,
                            || async move {
                                let credential = match credential {
                                    Some(credential) => credential,
                                    None => match source {
                                        TrackerSource::YouTrack => {
                                            usable(self.credentials.load(&validated))?
                                                .map(PreviewCredential::YouTrack)
                                        }
                                        TrackerSource::Jira => {
                                            usable(self.jira_credentials.load(&validated))?
                                                .map(PreviewCredential::Jira)
                                        }
                                    },
                                };
                                match credential {
                                    Some(PreviewCredential::Jira(credential)) => {
                                        let client = JiraClient::new(validated, credential)?;
                                        match client.list_project_short_names().await {
                                            Ok(names) => Ok(Ok(names)),
                                            Err(error) => Ok(Err(jira_list_failure(&error)?)),
                                        }
                                    }
                                    Some(PreviewCredential::YouTrack(token)) => {
                                        self.http
                                            .client(validated, token)?
                                            .trusting(self.trust_roots()?)?
                                            .list_project_short_names()
                                            .await
                                    }
                                    None => Ok(Err(TrackerIssueListFailure::SignInRequired)),
                                }
                            },
                        )
                        .await?
                }
                None => Err(TrackerIssueListFailure::ConnectionUnavailable),
            };
            let matched = match projects {
                Ok(projects) => matched_projects(pending, &projects),
                Err(reason) => {
                    lookup_failures.extend(pending.into_iter().map(|project_key| {
                        TrackerProjectLookupFailure {
                            connection_id: connection_id.clone(),
                            project_key,
                            reason: reason.clone(),
                        }
                    }));
                    continue;
                }
            };
            for prefix in matched {
                if let Some(binding) =
                    verified.iter_mut().find(|binding| binding.connection_id == connection_id)
                {
                    binding.prefixes.push(prefix);
                } else {
                    verified.push(RepositoryTrackerBinding {
                        repository_path: repo_path.to_owned(),
                        connection_id: connection_id.clone(),
                        prefixes: vec![prefix],
                    });
                }
            }
        }
        Ok(RepositoryTrackerBindingsOutcome {
            bindings: limit_verified_bindings(verified, &priority),
            lookup_failures,
        })
    }

    pub async fn refresh_project_lists(
        &self,
        candidates: &[RepositoryTrackerBinding],
    ) -> Result<(), Error> {
        let mut connection_ids: HashSet<String> =
            candidates.iter().map(|binding| binding.connection_id.clone()).collect();
        {
            let mut bindings = self.preview_bindings.lock().await;
            bindings.revision = bindings
                .revision
                .checked_add(1)
                .ok_or_else(|| invalid(PREVIEW_BINDING_REVISION_EXHAUSTED))?;
            connection_ids.extend(bindings.entries.keys().map(|key| key.1.clone()));
            bindings.entries.clear();
        }
        for connection_id in connection_ids {
            self.invalidate_connection(&connection_id).await?;
        }
        Ok(())
    }

    async fn connection_for_id(
        &self,
        connection_id: &str,
    ) -> Result<Option<TrackerConnection>, Error> {
        let store = Arc::clone(&self.store);
        let id = connection_id.to_owned();
        blocking_store(move || store::get_tracker_connection(&store, &id)).await
    }

    async fn connection_for_prefix(
        &self,
        bindings: &[RepositoryTrackerBinding],
        connection_id: &str,
        prefix: &str,
    ) -> Result<TrackerConnection, Error> {
        if !bindings.iter().any(|binding| {
            binding.connection_id == connection_id
                && binding.prefixes.iter().any(|key| key == prefix)
        }) {
            return Err(invalid(PREFIX_NOT_CONFIGURED));
        }
        let store = Arc::clone(&self.store);
        let connection_id = connection_id.to_owned();
        blocking_store(move || store::get_tracker_connection(&store, &connection_id))
            .await?
            .ok_or_else(|| invalid(CONNECTION_NOT_CONFIGURED))
    }
}

fn project_list_invalidated() -> Error {
    Error::JobCancelled {
        query_key: PROJECT_LIST_QUERY_KEY.to_owned(),
        sequence: 0,
        reason: PROJECT_LIST_INVALIDATED.to_owned(),
        cause: JobCancellationCause::SupersededByNewerRequest,
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn usable<T>(loaded: Result<Option<T>, Error>) -> Result<Option<T>, Error> {
    match loaded {
        Err(Error::Validation { reason }) if providers::jira::is_setting_fault(&reason) => Ok(None),
        loaded => loaded,
    }
}

fn jira_list_failure(error: &Error) -> Result<TrackerIssueListFailure, Error> {
    Ok(match error {
        Error::Authentication { .. } | Error::MissingCredential { .. } => {
            TrackerIssueListFailure::SignInRequired
        }
        Error::ProviderPermissionDenied { .. }
        | Error::ProviderAppBlocked { .. }
        | Error::ProviderSignOnRequired { .. } => TrackerIssueListFailure::PermissionDenied,
        Error::RateLimited { .. } => TrackerIssueListFailure::RateLimited {
            retry_after_seconds: providers::transport::tracker::rate_limit_seconds(error)?
                .ok_or_else(|| invalid("Jira rate limit was not classified"))?,
        },
        Error::Validation { reason } if providers::jira::is_setting_fault(reason) => {
            TrackerIssueListFailure::InvalidSetting { reason: reason.clone() }
        }
        Error::Validation { .. } | Error::ProviderResponseField { .. } => {
            TrackerIssueListFailure::InvalidResponse
        }
        _ => TrackerIssueListFailure::ConnectionUnavailable,
    })
}

async fn blocking_store<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Error::Ipc { detail: STORAGE_TASK_FAILED.to_owned() })?
}

async fn previous_connection_at_origin(
    service: &TrackerService,
    connection: &TrackerConnection,
) -> Result<Option<TrackerConnection>, Error> {
    let store = Arc::clone(&service.store);
    let connection_id = connection.connection_id.clone();
    let previous =
        blocking_store(move || store::get_tracker_connection(&store, &connection_id)).await?;
    if previous
        .as_ref()
        .is_some_and(|old| old.base_url != connection.base_url || old.source != connection.source)
    {
        return Err(invalid(CONNECTION_ORIGIN_CHANGED));
    }
    Ok(previous)
}

pub fn issue_prefix(issue_id: &str) -> Result<&str, Error> {
    issue_tracker::validate_issue_id(issue_id)?;
    let (prefix, _) = issue_id.split_once('-').ok_or_else(|| invalid(INVALID_ISSUE_KEY))?;
    Ok(prefix)
}

pub async fn list_connections_impl(
    service: &TrackerService,
) -> Result<Vec<TrackerConnection>, Error> {
    let _edit = service.edits.lock().await;
    let store = Arc::clone(&service.store);
    blocking_store(move || store::list_tracker_connections(&store)).await
}

pub async fn require_connection_impl(
    service: &TrackerService,
    connection_id: &str,
) -> Result<TrackerConnection, Error> {
    service.connection_for_id(connection_id).await?.ok_or_else(|| Error::RecordNotFound {
        table: TRACKER_CONNECTIONS_TABLE,
        detail: connection_id.to_owned(),
    })
}

pub async fn jira_email_impl(
    service: &TrackerService,
    connection: &TrackerConnection,
) -> Result<Option<String>, Error> {
    if connection.source != TrackerSource::Jira {
        return Ok(None);
    }
    let validated = ValidatedTrackerConnection::new(connection)?;
    let jira_credentials = Arc::clone(&service.jira_credentials);
    blocking_store(move || {
        Ok(jira_credentials.load(&validated)?.map(|stored| stored.email().to_owned()))
    })
    .await
}

pub async fn connect_impl(
    service: &TrackerService,
    connection: TrackerConnection,
    access_token: String,
) -> Result<TrackerPersistence, Error> {
    connect_with_token(service, connection, ApiToken::new(&access_token)?).await
}

async fn connect_with_token(
    service: &TrackerService,
    connection: TrackerConnection,
    token: ApiToken,
) -> Result<TrackerPersistence, Error> {
    if connection.source != TrackerSource::YouTrack {
        return Err(invalid("Jira Cloud requires an account email"));
    }
    let canonical = ValidatedTrackerConnection::new(&connection)?.connection().clone();
    store::validate_tracker_connection(&canonical)?;
    previous_connection_at_origin(service, &canonical).await?;
    let client =
        service.http.client(ValidatedTrackerConnection::new(&canonical)?, token.clone())?;
    client.trusting(service.trust_roots()?)?.verify_account().await?;
    replace_credentialed_connection(
        service,
        canonical,
        None,
        |validated, update| service.credentials.save_guarded(validated, &token, update),
        |validated, update| service.credentials.disconnect_guarded(validated, update),
    )
    .await
}

pub async fn connect_jira_impl(
    service: &TrackerService,
    connection: TrackerConnection,
    email: String,
    access_token: String,
) -> Result<TrackerPersistence, Error> {
    let credential = JiraCredential::new(&email, ApiToken::new(&access_token)?)?;
    connect_jira_with_credential(service, connection, credential).await
}

async fn connect_jira_with_credential(
    service: &TrackerService,
    connection: TrackerConnection,
    credential: JiraCredential,
) -> Result<TrackerPersistence, Error> {
    if connection.source != TrackerSource::Jira {
        return Err(invalid("connection is not Jira Cloud"));
    }
    let canonical = ValidatedTrackerConnection::new(&connection)?.connection().clone();
    store::validate_tracker_connection(&canonical)?;
    previous_connection_at_origin(service, &canonical).await?;
    let client = JiraClient::new(
        ValidatedTrackerConnection::new(&canonical)?,
        JiraCredential::new(credential.email(), credential.token().clone())?,
    )?;
    client.verify_account().await?;
    replace_credentialed_connection(
        service,
        canonical,
        Some(credential.email()),
        |validated, update| service.jira_credentials.save_guarded(validated, &credential, update),
        |validated, update| service.jira_credentials.disconnect_guarded(validated, update),
    )
    .await
}

async fn replace_credentialed_connection(
    service: &TrackerService,
    canonical: TrackerConnection,
    jira_email: Option<&str>,
    save: impl FnOnce(&ValidatedTrackerConnection, Arc<dyn Send + Sync>) -> Result<(), Error>,
    disconnect: impl FnOnce(&ValidatedTrackerConnection, Arc<dyn Send + Sync>) -> Result<(), Error>,
) -> Result<TrackerPersistence, Error> {
    let _edit = service.edits.lock().await;
    let lock = service.store.provider_refresh_lock();
    let connection_id = canonical.connection_id.clone();
    let _connection_lock = blocking_store(move || lock.acquire(&connection_id)).await?;
    let previous = previous_connection_at_origin(service, &canonical).await?;
    let validated = ValidatedTrackerConnection::new(&canonical)?;
    let renewal = match (jira_email, &previous) {
        (Some(email), Some(_)) => {
            service.jira_credentials.load(&validated)?.is_some_and(|prior| prior.email() == email)
        }
        _ => false,
    };
    let credential_update = if renewal {
        let store = Arc::clone(&service.store);
        let id = canonical.connection_id.clone();
        Arc::new(blocking_store(move || store::renew_jira_credentials(&store, &id)).await?)
    } else {
        service.begin_credential_update(&canonical.connection_id).await?
    };
    service.invalidate_connection(&canonical.connection_id).await?;
    save(&validated, Arc::clone(&credential_update) as Arc<dyn Send + Sync>)?;
    let store = Arc::clone(&service.store);
    let saved = canonical.clone();
    let persisted = blocking_store(move || store::put_tracker_connection(&store, &saved)).await;
    persist_connected_tracker(
        canonical,
        previous.is_some(),
        || persisted,
        || disconnect(&validated, credential_update as Arc<dyn Send + Sync>),
    )
}

pub async fn update_connection_impl(
    service: &TrackerService,
    connection: TrackerConnection,
    email: Option<String>,
    token: Option<String>,
) -> Result<TrackerPersistence, Error> {
    let validated = ValidatedTrackerConnection::new(&connection)?;
    match connection.source {
        TrackerSource::YouTrack => {
            let token = match token {
                Some(token) => ApiToken::new(&token)?,
                None => service
                    .credentials
                    .load(&validated)?
                    .ok_or_else(|| invalid(CONNECTION_NOT_CONFIGURED))?,
            };
            connect_with_token(service, connection, token).await
        }
        TrackerSource::Jira => {
            let stored = service.jira_credentials.load(&validated)?;
            let email = match (email, &stored) {
                (Some(email), _) => email,
                (None, Some(stored)) => stored.email().to_owned(),
                (None, None) => return Err(invalid(CONNECTION_NOT_CONFIGURED)),
            };
            let token = match (token, stored) {
                (Some(token), _) => ApiToken::new(&token)?,
                (None, Some(stored)) => stored.token().clone(),
                (None, None) => return Err(invalid(CONNECTION_NOT_CONFIGURED)),
            };
            connect_jira_with_credential(service, connection, JiraCredential::new(&email, token)?)
                .await
        }
    }
}

pub async fn disconnect_impl(
    service: &TrackerService,
    connection: TrackerConnection,
) -> Result<(), Error> {
    disconnect_connection(service, connection, false).await
}

pub async fn remove_leftover_credentials_impl(
    service: &TrackerService,
    connection: TrackerConnection,
) -> Result<(), Error> {
    disconnect_connection(service, connection, true).await
}

async fn disconnect_connection(
    service: &TrackerService,
    connection: TrackerConnection,
    credentials_only: bool,
) -> Result<(), Error> {
    let _edit = service.edits.lock().await;
    let canonical = ValidatedTrackerConnection::new(&connection)?.connection().clone();
    let lock = service.store.provider_refresh_lock();
    let connection_id = canonical.connection_id.clone();
    let _connection_lock = blocking_store(move || lock.acquire(&connection_id)).await?;
    let store = Arc::clone(&service.store);
    let connection_id = canonical.connection_id.clone();
    let previous =
        blocking_store(move || store::get_tracker_connection(&store, &connection_id)).await?;
    let credential_update = if previous.is_some() {
        let store = Arc::clone(&service.store);
        let connection_id = canonical.connection_id.clone();
        blocking_store(move || store::begin_tracker_removal_update(&store, &connection_id))
            .await
            .map(Arc::new)?
    } else {
        service.begin_credential_update(&canonical.connection_id).await?
    };
    if previous
        .as_ref()
        .is_some_and(|old| old.base_url != canonical.base_url || old.source != canonical.source)
    {
        return Err(invalid(CONNECTION_ORIGIN_MISMATCH));
    }
    if credentials_only && previous.is_some() {
        return Err(invalid(CONNECTION_ALREADY_SAVED));
    }
    service.invalidate_connection(&canonical.connection_id).await?;
    let validated = ValidatedTrackerConnection::new(&canonical)?;
    match canonical.source {
        TrackerSource::YouTrack => service.credentials.disconnect_guarded(
            &validated,
            Arc::clone(&credential_update) as Arc<dyn Send + Sync>,
        )?,
        TrackerSource::Jira => service.jira_credentials.disconnect_guarded(
            &validated,
            Arc::clone(&credential_update) as Arc<dyn Send + Sync>,
        )?,
    }
    if previous.is_some() {
        let store = Arc::clone(&service.store);
        let connection_id = canonical.connection_id.clone();
        blocking_store(move || store::remove_tracker_connection(&store, &connection_id)).await?;
    }
    Ok(())
}

pub fn bindings_from_sources(
    store: &store::SqlStore,
    repo_path: &str,
    sources: &IssuePrefixSources,
) -> Result<Vec<RepositoryTrackerBinding>, Error> {
    if sources.branches.len() > MAX_ISSUE_PREFIX_REFS
        || sources.summaries.len() > ISSUE_PREFIX_COMMIT_WINDOW
    {
        return Err(invalid("issue prefix history window exceeded"));
    }
    let configured = store::get_repository_tracker_bindings(store, Path::new(repo_path))?;
    let connections = store::list_tracker_connections(store)?;
    let prefixes = source_prefixes(sources);
    Ok(resolve_bindings(repo_path, configured, &connections, &prefixes))
}

pub fn source_prefixes(sources: &IssuePrefixSources) -> Vec<String> {
    let texts = sources
        .branches
        .iter()
        .filter_map(branch_issue_short_name)
        .chain(sources.summaries.iter().map(String::as_str));
    detected_prefixes(texts)
}

pub fn require_known_projects(keys: &[String], projects: &[TrackerProject]) -> Result<(), Error> {
    let unknown: Vec<&str> = keys
        .iter()
        .filter(|key| !projects.iter().any(|project| &project.key == *key))
        .map(String::as_str)
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    Err(invalid(&format!("{UNKNOWN_PROJECTS}: {}", unknown.join(", "))))
}

pub fn suggested_first(
    mut projects: Vec<TrackerProject>,
    detected: &[String],
) -> (Vec<TrackerProject>, usize) {
    let rank = |project: &TrackerProject| {
        detected.iter().position(|prefix| prefix.eq_ignore_ascii_case(&project.key))
    };
    projects.sort_by_cached_key(|project| match rank(project) {
        Some(position) => (false, position, String::new()),
        None => (true, 0, project.key.to_ascii_lowercase()),
    });
    let suggested = projects.iter().filter(|project| rank(project).is_some()).count();
    (projects, suggested)
}

pub fn branch_issue_short_name(branch: &BranchRef) -> Option<&str> {
    match branch.kind {
        RefKind::LocalBranch => Some(branch.name.as_str()),
        RefKind::RemoteBranch => branch
            .remote_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .and_then(|name| branch.name.strip_prefix(name))
            .and_then(|name| name.strip_prefix('/'))
            .filter(|name| !name.is_empty()),
        RefKind::Tag => None,
    }
}

pub fn detected_prefixes<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut prefixes = HashMap::<String, (usize, usize)>::new();
    let mut remaining_scan_bytes = MAX_ISSUE_PREFIX_SCAN_BYTES;
    for text in texts {
        if remaining_scan_bytes == 0 {
            break;
        }
        let scanned_bytes = if text.len() <= remaining_scan_bytes {
            text.len()
        } else {
            text.char_indices()
                .take_while(|(index, character)| {
                    index + character.len_utf8() <= remaining_scan_bytes
                })
                .last()
                .map_or(0, |(index, character)| index + character.len_utf8())
        };
        remaining_scan_bytes -= scanned_bytes;
        let text = &text[..scanned_bytes];
        for (start, _) in text.match_indices('-') {
            let left = &text[..start];
            let prefix = left
                .rsplit(|character: char| {
                    !character.is_ascii_alphabetic()
                        && !character.is_ascii_digit()
                        && character != '_'
                })
                .next();
            let Some(prefix) = prefix else { continue };
            let digits = text[start + 1..].chars().take_while(char::is_ascii_digit).count();
            let end = start + 1 + digits;
            let bounded = start >= prefix.len() && end <= text.len();
            let valid =
                bounded
                    && !prefix.is_empty()
                    && prefix.len() <= MAX_PREFIX_BYTES
                    && prefix.starts_with(|character: char| character.is_ascii_alphabetic())
                    && digits > 0
                    && digits <= MAX_ISSUE_DIGITS
                    && text[..start - prefix.len()].chars().next_back().is_none_or(|character| {
                        !character.is_ascii_alphanumeric() && character != '_'
                    })
                    && text[end..].chars().next().is_none_or(|character| {
                        !character.is_ascii_alphanumeric() && character != '_'
                    });
            if valid {
                if prefixes.len() == MAX_DETECTED_ISSUE_PREFIXES {
                    if let Some((_, (count, _))) =
                        prefixes.iter_mut().find(|(key, _)| key.eq_ignore_ascii_case(prefix))
                    {
                        *count += 1;
                    }
                    continue;
                }
                let position = prefixes.len();
                prefixes.entry(prefix.to_ascii_uppercase()).or_insert((0, position)).0 += 1;
            }
        }
    }
    let mut prefixes: Vec<_> = prefixes.into_iter().collect();
    prefixes.sort_by(|(_, (left_count, left_position)), (_, (right_count, right_position))| {
        right_count.cmp(left_count).then_with(|| left_position.cmp(right_position))
    });
    prefixes.into_iter().map(|(prefix, _)| prefix).collect()
}

pub fn resolve_bindings(
    repo_path: &str,
    mut configured: Vec<RepositoryTrackerBinding>,
    connections: &[TrackerConnection],
    detected: &[String],
) -> Vec<RepositoryTrackerBinding> {
    let claimed: HashSet<_> =
        configured.iter().flat_map(|binding| binding.prefixes.iter()).collect();
    let automatic: Vec<_> =
        detected.iter().filter(|prefix| !claimed.contains(prefix)).cloned().collect();
    if !automatic.is_empty() {
        for connection in connections {
            if let Some(binding) = configured
                .iter_mut()
                .find(|binding| binding.connection_id == connection.connection_id)
            {
                binding.prefixes.extend(automatic.iter().cloned());
            } else {
                configured.push(RepositoryTrackerBinding {
                    repository_path: repo_path.to_owned(),
                    connection_id: connection.connection_id.clone(),
                    prefixes: automatic.clone(),
                });
            }
        }
    }
    configured
}

pub fn limit_verified_bindings(
    bindings: Vec<RepositoryTrackerBinding>,
    priority: &[String],
) -> Vec<RepositoryTrackerBinding> {
    let available: HashSet<String> =
        bindings.iter().flat_map(|binding| binding.prefixes.iter().cloned()).collect();
    let admitted: HashSet<String> = priority
        .iter()
        .filter(|prefix| available.contains(*prefix))
        .take(MAX_REPOSITORY_ISSUE_PREFIXES)
        .cloned()
        .collect();
    bindings
        .into_iter()
        .filter_map(|mut binding| {
            binding.prefixes.retain(|prefix| admitted.contains(prefix));
            (!binding.prefixes.is_empty()).then_some(binding)
        })
        .collect()
}

pub fn put_binding_impl(
    store: &store::SqlStore,
    binding: &RepositoryTrackerBinding,
) -> Result<(), Error> {
    store::put_repository_tracker_binding(store, binding)
}

pub fn remove_binding_impl(
    store: &store::SqlStore,
    repo_path: &str,
    connection_id: &str,
) -> Result<(), Error> {
    store::remove_repository_tracker_binding(store, Path::new(repo_path), connection_id)
}

pub async fn put_binding_admitted<F, Fut, E>(
    service: &TrackerService,
    binding: RepositoryTrackerBinding,
    admitted: F,
) -> Result<(), E>
where
    F: FnOnce(Arc<store::SqlStore>, RepositoryTrackerBinding) -> Fut,
    Fut: Future<Output = Result<(), E>>,
    E: From<Error>,
{
    let _edit = service.edits.lock().await;
    let connection_id = binding.connection_id.clone();
    admitted(Arc::clone(&service.store), binding).await?;
    service.invalidate_bindings(&connection_id).await?;
    Ok(())
}

pub async fn remove_binding_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    admitted: F,
) -> Result<(), E>
where
    F: FnOnce(Arc<store::SqlStore>, String, String) -> Fut,
    Fut: Future<Output = Result<(), E>>,
    E: From<Error>,
{
    let _edit = service.edits.lock().await;
    admitted(Arc::clone(&service.store), repo_path, connection_id.clone()).await?;
    service.invalidate_bindings(&connection_id).await?;
    Ok(())
}

async fn preview_connection_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    requested_prefixes: &[&str],
    memoize: bool,
    admitted: F,
) -> Result<Option<(PreviewBinding, PreviewContext)>, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error>,
{
    let Some(context) = service.preview_context(&connection_id).await? else {
        return Ok(None);
    };
    let generation = &context.generation;
    let key = (repo_path.clone(), connection_id.clone());
    let (revision, cached) = {
        let bindings = service.preview_bindings.lock().await;
        let cached = bindings
            .entries
            .get(&key)
            .filter(|entry| memoize && entry.generation == generation.number())
            .map(|entry| entry.binding.clone());
        (bindings.revision, cached)
    };
    if let Some(binding) = cached
        && requested_prefixes.iter().all(|prefix| binding.prefixes.contains(*prefix))
    {
        if !service.preview_is_current(&connection_id, &context).await? {
            return Ok(None);
        }
        return Ok(Some((binding, context)));
    }
    let candidates = admitted(Arc::clone(&service.store), repo_path.clone()).await?;
    let current_revision = service.preview_bindings.lock().await.revision;
    if current_revision != revision || !service.preview_is_current(&connection_id, &context).await?
    {
        return Ok(None);
    }
    let relevant =
        candidates.into_iter().filter(|binding| binding.connection_id == connection_id).collect();
    let verified = service.verify_detected_bindings(&repo_path, relevant, false).await?;
    let prefix = requested_prefixes.first().ok_or_else(|| invalid(INVALID_ISSUE_KEY))?;
    let connection =
        service.connection_for_prefix(&verified.bindings, &connection_id, prefix).await?;
    if !service.preview_is_current(&connection_id, &context).await? {
        return Ok(None);
    }
    let prefixes: HashSet<String> = verified
        .bindings
        .into_iter()
        .filter(|binding| binding.connection_id == connection_id)
        .flat_map(|binding| binding.prefixes)
        .collect();
    if !requested_prefixes.iter().all(|prefix| prefixes.contains(*prefix)) {
        return Err(E::from(invalid(PREFIX_NOT_CONFIGURED)));
    }
    let binding = PreviewBinding { connection, prefixes };
    let mut bindings = service.preview_bindings.lock().await;
    if bindings.revision != revision {
        return Ok(None);
    }
    if memoize {
        if bindings.entries.len() >= PREVIEW_BINDING_MEMO_CAPACITY
            && !bindings.entries.contains_key(&key)
        {
            let oldest = bindings
                .entries
                .keys()
                .next()
                .cloned()
                .ok_or_else(|| E::from(invalid("issue preview binding memo state invalid")))?;
            bindings.entries.remove(&oldest);
        }
        bindings.entries.insert(
            key,
            PreviewBindingMemoEntry { generation: generation.number(), binding: binding.clone() },
        );
    }
    Ok(Some((binding, context)))
}

pub(crate) fn bound_connections(
    configured: &[RepositoryTrackerBinding],
    prefix: &str,
) -> Result<Vec<String>, Error> {
    let connections = configured
        .iter()
        .filter(|binding| binding.prefixes.iter().any(|known| known == prefix))
        .map(|binding| binding.connection_id.clone())
        .collect::<Vec<_>>();
    if connections.is_empty() {
        return Err(invalid(PREFIX_UNBOUND));
    }
    Ok(connections)
}

pub(crate) async fn preview_admission_holds<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    prefix: &str,
    admitted: F,
) -> Result<bool, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error>,
{
    Ok(preview_connection_admitted(service, repo_path, connection_id, &[prefix], true, admitted)
        .await?
        .is_some())
}

pub async fn sources_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    issue_id: String,
    admitted: F,
) -> Result<Vec<TrackerIssueOutcome>, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error> + for<'a> From<&'a Error>,
{
    let prefix = issue_prefix(&issue_id)?;
    let configured = admitted(Arc::clone(&service.store), repo_path.clone()).await?;
    let connections = bound_connections(&configured, prefix)?;
    let mut outcomes = Vec::with_capacity(connections.len());
    for connection_id in connections {
        let configured = configured.clone();
        outcomes.push(
            preview_admitted(
                service,
                repo_path.clone(),
                connection_id,
                issue_id.clone(),
                move |_, _| async move { Ok::<_, E>(configured) },
            )
            .await?,
        );
    }
    Ok(outcomes)
}

pub async fn preview_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_id: String,
    admitted: F,
) -> Result<TrackerIssueOutcome, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error> + for<'a> From<&'a Error>,
{
    preview_admitted_with_request(
        service,
        repo_path,
        connection_id,
        issue_id,
        None,
        PreviewRead::Detail,
        admitted,
    )
    .await
}

async fn preview_admitted_with_request<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_id: String,
    request_id: Option<&str>,
    mode: PreviewRead,
    admitted: F,
) -> Result<TrackerIssueOutcome, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error> + for<'a> From<&'a Error>,
{
    let prefix = issue_prefix(&issue_id)?;
    let Some((binding, context)) = preview_connection_admitted(
        service,
        repo_path,
        connection_id.clone(),
        std::slice::from_ref(&prefix),
        mode != PreviewRead::Detail,
        admitted,
    )
    .await?
    else {
        return Ok(preview_unavailable(connection_id, issue_id));
    };
    let validated = ValidatedTrackerConnection::new(&binding.connection)?;
    let cached = match mode {
        PreviewRead::Hover => {
            service.cache.lookup_fresh(&validated, &issue_id, &context.generation)?
        }
        PreviewRead::Detail => {
            service.cache.lookup_detail_fresh(&validated, &issue_id, &context.generation)?
        }
        PreviewRead::Refresh => None,
    };
    if let Some(outcome) = cached {
        return if service.preview_is_current(&connection_id, &context).await? {
            Ok(outcome)
        } else {
            Ok(preview_unavailable(connection_id, issue_id))
        };
    }
    let client = service.preview_client(&binding.connection, &context).await?;
    if !service.preview_is_current(&connection_id, &context).await? {
        return Ok(preview_unavailable(connection_id, issue_id));
    }
    let result = match client {
        Some(client) => {
            let generation = context.generation.clone();
            let result = match mode {
                PreviewRead::Hover => {
                    service
                        .cache
                        .lookup_with_request(client, &issue_id, generation, request_id)
                        .await
                }
                PreviewRead::Refresh => {
                    service
                        .cache
                        .lookup_revalidated_with_request(client, &issue_id, generation, request_id)
                        .await
                }
                PreviewRead::Detail => {
                    service.cache.lookup_detail(client, &issue_id, generation).await
                }
            };
            result.map_err(|error| E::from(error.as_ref()))
        }
        None => Ok(TrackerIssueOutcome::SignInRequired {
            connection_id: connection_id.clone(),
            issue_id: issue_id.clone(),
        }),
    };
    if !service.preview_is_current(&connection_id, &context).await? {
        return Ok(preview_unavailable(connection_id, issue_id));
    }
    result
}

fn preview_unavailable(connection_id: String, issue_id: String) -> TrackerIssueOutcome {
    TrackerIssueOutcome::Unavailable {
        connection_id,
        issue_id,
        reason: shared_types::TrackerUnavailableReason::ConnectionUnavailable,
    }
}

pub async fn preview_request_mode_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_id: String,
    request_id: String,
    revalidate: bool,
    admitted: F,
) -> Result<TrackerIssueOutcome, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error> + for<'a> From<&'a Error>,
{
    let (_request, mut cancelled) = service.begin_preview_request(&request_id)?;
    if *cancelled.borrow() {
        return Err(E::from(invalid("issue preview request cancelled")));
    }
    let mode = if revalidate { PreviewRead::Refresh } else { PreviewRead::Hover };
    tokio::select!(
        biased;
        changed = cancelled.changed() => {
            changed.map_err(|_| E::from(invalid("issue preview cancellation unavailable")))?;
            Err(E::from(invalid("issue preview request cancelled")))
        },
        result = preview_admitted_with_request(service, repo_path, connection_id, issue_id, Some(&request_id), mode, admitted) => result,
    )
}

pub async fn batch_previews_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_ids: Vec<String>,
    request_id: String,
    admitted: F,
) -> Result<Vec<TrackerIssueOutcome>, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error>,
{
    let (_request, mut cancelled) = service.begin_preview_request(&request_id)?;
    if *cancelled.borrow() {
        return Ok(Vec::new());
    }
    tokio::select!(
        biased;
        changed = cancelled.changed() => {
            changed.map_err(|_| E::from(invalid("issue preview batch cancellation unavailable")))?;
            Ok(Vec::new())
        },
        result = batch_previews_inner(service, repo_path, connection_id, issue_ids, admitted) => result,
    )
}

async fn batch_previews_inner<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_ids: Vec<String>,
    admitted: F,
) -> Result<Vec<TrackerIssueOutcome>, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error>,
{
    if issue_ids.is_empty() || issue_ids.len() > issue_tracker::PREVIEW_BATCH_CAPACITY {
        return Err(E::from(invalid("invalid issue preview batch size")));
    }
    let mut requested = HashSet::new();
    let mut prefixes = Vec::with_capacity(issue_ids.len());
    for issue_id in &issue_ids {
        prefixes.push(issue_prefix(issue_id)?);
        if !requested.insert(issue_id) {
            return Err(E::from(invalid("duplicate issue preview batch key")));
        }
    }
    let Some((binding, context)) = preview_connection_admitted(
        service,
        repo_path,
        connection_id.clone(),
        &prefixes,
        true,
        admitted,
    )
    .await?
    else {
        return Ok(issue_ids
            .into_iter()
            .map(|issue_id| preview_unavailable(connection_id.clone(), issue_id))
            .collect());
    };
    let client = service.preview_client(&binding.connection, &context).await?;
    if !service.preview_is_current(&connection_id, &context).await? {
        return Ok(issue_ids
            .into_iter()
            .map(|issue_id| preview_unavailable(connection_id.clone(), issue_id))
            .collect());
    }
    let result = match client {
        Some(client) => service
            .cache
            .warm_outcomes(client, &issue_ids, context.generation.clone())
            .await
            .map_err(E::from),
        None => Ok(issue_ids
            .iter()
            .map(|issue_id| TrackerIssueOutcome::SignInRequired {
                connection_id: connection_id.clone(),
                issue_id: issue_id.clone(),
            })
            .collect()),
    };
    if !service.preview_is_current(&connection_id, &context).await? {
        return Ok(issue_ids
            .into_iter()
            .map(|issue_id| preview_unavailable(connection_id.clone(), issue_id))
            .collect());
    }
    result
}

pub async fn list_issues_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    project_key: String,
    offset: u32,
    scope: TrackerIssueQuery,
    admitted: F,
) -> Result<TrackerIssueListOutcome, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error>,
{
    issue_tracker::validate_prefix(&project_key)?;
    if offset > issue_tracker::ISSUE_MAX_OFFSET
        || !offset.is_multiple_of(issue_tracker::ISSUE_PAGE_SIZE as u32)
    {
        return Err(invalid("invalid issue tracker page offset").into());
    }
    let (key, client, generation, request_version, connection, lookup_failures) = {
        let _edit = service.edits.lock().await;
        let candidates = admitted(Arc::clone(&service.store), repo_path.clone()).await?;
        let relevant = candidates
            .into_iter()
            .filter(|binding| binding.connection_id == connection_id)
            .collect();
        let verified = service.verify_detected_bindings(&repo_path, relevant, false).await?;
        let Some(binding) = verified.bindings.iter().find(|binding| {
            binding.connection_id == connection_id
                && binding.prefixes.iter().any(|prefix| prefix == &project_key)
        }) else {
            let failure = verified
                .lookup_failures
                .iter()
                .find(|failure| failure.project_key == project_key)
                .map(|failure| failure.reason.clone());
            return Ok(match failure {
                Some(reason) => TrackerIssueListOutcome::Unavailable {
                    reason,
                    lookup_failures: verified.lookup_failures,
                },
                None => TrackerIssueListOutcome::MissingMapping {
                    lookup_failures: verified.lookup_failures,
                },
            });
        };
        let connection =
            service.connection_for_prefix(&verified.bindings, &connection_id, &project_key).await?;
        let key = (
            binding.repository_path.clone(),
            connection.connection_id.clone(),
            connection.base_url.clone(),
            project_key.clone(),
            scope,
            offset,
        );
        let client = service.client(&connection)?;
        let request_version = service.issue_lists.next_request_version()?;
        let generation = service.issue_lists.begin_request(&connection_id).await?;
        (key, client, generation, request_version, connection, verified.lookup_failures)
    };
    fetch_issue_list(
        service,
        IssueListFetch {
            key,
            client,
            generation,
            request_version,
            connection,
            project_key,
            offset,
            scope,
            lookup_failures,
        },
    )
    .await
    .map_err(E::from)
}

struct IssueListFetch {
    key: IssueListKey,
    client: Option<TrackerClient>,
    generation: u64,
    request_version: u64,
    connection: TrackerConnection,
    project_key: String,
    offset: u32,
    scope: TrackerIssueQuery,
    lookup_failures: Vec<TrackerProjectLookupFailure>,
}

async fn fetch_issue_list(
    service: &TrackerService,
    fetch: IssueListFetch,
) -> Result<TrackerIssueListOutcome, Error> {
    let IssueListFetch {
        key,
        client,
        generation,
        request_version,
        connection,
        project_key,
        offset,
        scope,
        lookup_failures,
    } = fetch;
    if connection.source == TrackerSource::Jira {
        let jira = match JiraClient::from_keychain(&connection) {
            Err(Error::Validation { reason }) if providers::jira::is_setting_fault(&reason) => {
                Err(TrackerIssueListFailure::InvalidSetting { reason })
            }
            loaded => loaded?.ok_or(TrackerIssueListFailure::SignInRequired),
        };
        let mut jira_cursor = None;
        let fetched = match jira {
            Err(failure) => TrackerIssueFetch::Failed(failure),
            Ok(jira) => {
                let jql = match scope {
                    TrackerIssueQuery::Assigned => format!(
                        "project = {project_key} AND assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC"
                    ),
                    TrackerIssueQuery::Open => format!(
                        "project = {project_key} AND statusCategory != Done ORDER BY updated DESC"
                    ),
                };
                let cursor = service.issue_lists.jira_cursor(&key, generation).await;
                match jira
                    .search_issues_from_cursor(
                        &jql,
                        issue_tracker::ISSUE_PAGE_SIZE as u32,
                        offset,
                        cursor,
                    )
                    .await
                {
                    Ok((issues, next)) => {
                        jira_cursor = next;
                        TrackerIssueFetch::Page { issues, has_more: jira_cursor.is_some() }
                    }
                    Err(error) => TrackerIssueFetch::Failed(jira_list_failure(&error)?),
                }
            }
        };
        return settle_issue_list_fetch(
            service,
            IssueListSettlement {
                key,
                jira_cursor,
                generation,
                request_version,
                connection,
                offset,
                lookup_failures,
            },
            fetched,
        )
        .await;
    }
    let Some(client) = client else {
        service
            .issue_lists
            .remove_if_current(&key, &connection.connection_id, generation, request_version)
            .await;
        return Ok(TrackerIssueListOutcome::Unavailable {
            reason: TrackerIssueListFailure::SignInRequired,
            lookup_failures,
        });
    };
    let fetched = match scope {
        TrackerIssueQuery::Assigned => client.assigned_open_issues(&project_key, offset).await?,
        TrackerIssueQuery::Open => client.open_issues(&project_key, offset).await?,
    };
    settle_issue_list_fetch(
        service,
        IssueListSettlement {
            key,
            jira_cursor: None,
            generation,
            request_version,
            connection,
            offset,
            lookup_failures,
        },
        fetched,
    )
    .await
}

struct IssueListSettlement {
    key: IssueListKey,
    jira_cursor: Option<JiraSearchCursor>,
    generation: u64,
    request_version: u64,
    connection: TrackerConnection,
    offset: u32,
    lookup_failures: Vec<TrackerProjectLookupFailure>,
}

async fn settle_issue_list_fetch(
    service: &TrackerService,
    settlement: IssueListSettlement,
    fetched: TrackerIssueFetch,
) -> Result<TrackerIssueListOutcome, Error> {
    let IssueListSettlement {
        key,
        jira_cursor,
        generation,
        request_version,
        connection,
        offset,
        lookup_failures,
    } = settlement;
    match fetched {
        TrackerIssueFetch::Page { issues, has_more } => {
            let records = issues
                .iter()
                .map(|issue| providers::issue_sources::tracker(&connection, issue))
                .collect::<Result<Vec<_>, Error>>()?;
            let next_offset = if has_more {
                offset
                    .checked_add(issue_tracker::ISSUE_PAGE_SIZE as u32)
                    .filter(|next| *next <= issue_tracker::ISSUE_MAX_OFFSET)
            } else {
                None
            };
            let fetched_at_millis = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| invalid(ISSUE_LIST_CLOCK_FAILED))?
                .as_millis();
            let fetched_at_millis =
                u64::try_from(fetched_at_millis).map_err(|_| invalid(ISSUE_LIST_CLOCK_FAILED))?;
            let cached = CachedIssueList {
                issues: issues.clone(),
                next_offset,
                jira_cursor: jira_cursor.map(Box::new),
                fetched_at_millis,
                fetched_at: Instant::now(),
                request_version,
            };
            let inserted = service
                .issue_lists
                .insert_if_current(key, &connection.connection_id, generation, cached)
                .await;
            match inserted {
                IssueListInsert::Invalidated => Ok(TrackerIssueListOutcome::Unavailable {
                    reason: TrackerIssueListFailure::ConnectionUnavailable,
                    lookup_failures,
                }),
                IssueListInsert::Inserted => Ok(TrackerIssueListOutcome::Fresh {
                    issues,
                    records,
                    lookup_failures,
                    next_offset,
                    fetched_at_millis,
                }),
                IssueListInsert::NewerEntry(entry) => {
                    let records = entry
                        .issues
                        .iter()
                        .map(|issue| providers::issue_sources::tracker(&connection, issue))
                        .collect::<Result<Vec<_>, Error>>()?;
                    Ok(TrackerIssueListOutcome::Fresh {
                        issues: entry.issues,
                        records,
                        lookup_failures,
                        next_offset: entry.next_offset,
                        fetched_at_millis: entry.fetched_at_millis,
                    })
                }
            }
        }
        TrackerIssueFetch::Failed(reason) => {
            if service.issue_lists.generation(&connection.connection_id).await != Some(generation) {
                return Ok(TrackerIssueListOutcome::Unavailable {
                    reason: TrackerIssueListFailure::ConnectionUnavailable,
                    lookup_failures,
                });
            }
            if matches!(
                reason,
                TrackerIssueListFailure::PermissionDenied | TrackerIssueListFailure::SignInRequired
            ) {
                service
                    .issue_lists
                    .remove_if_current(&key, &connection.connection_id, generation, request_version)
                    .await;
                return Ok(TrackerIssueListOutcome::Unavailable { reason, lookup_failures });
            }
            match service.issue_lists.get(&key).await.filter(|entry| {
                entry.fetched_at.elapsed().as_secs() <= ISSUE_LIST_CACHE_AGE_SECONDS
            }) {
                Some(entry) => {
                    let records = entry
                        .issues
                        .iter()
                        .map(|issue| providers::issue_sources::tracker(&connection, issue))
                        .collect::<Result<Vec<_>, Error>>()?;
                    Ok(TrackerIssueListOutcome::Stale {
                        issues: entry.issues.clone(),
                        records,
                        lookup_failures,
                        next_offset: entry.next_offset,
                        fetched_at_millis: entry.fetched_at_millis,
                        reason,
                    })
                }
                None => Ok(TrackerIssueListOutcome::Unavailable { reason, lookup_failures }),
            }
        }
    }
}

pub async fn open_issue_admitted<F, Fut, O, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_id: String,
    admitted: F,
    open: O,
) -> Result<(), E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    O: FnOnce(String) -> Result<(), E>,
    E: From<Error>,
{
    let prefix = issue_prefix(&issue_id)?;
    let _edit = service.edits.lock().await;
    let bindings = admitted(Arc::clone(&service.store), repo_path).await?;
    let connection = service.connection_for_prefix(&bindings, &connection_id, prefix).await?;
    let url = ValidatedTrackerConnection::new(&connection)?.issue_url(&issue_id)?;
    drop(_edit);
    open(url)
}

pub enum JiraIssueAction {
    Transitions,
    Transition(String),
    Comment(String),
    RemotePrLink { url: String, title: String },
}

pub enum JiraIssueRead {
    List { project_key: String, offset: u32 },
    Show { issue_id: String },
    Search { jql: String, offset: u32 },
}

pub enum JiraIssueReadOutcome {
    Page { issues: Vec<TrackerIssuePreview>, offset: u32, has_more: bool },
    Issue(TrackerIssueOutcome),
}

pub type JiraSearchPage = (Vec<TrackerIssuePreview>, bool);
pub type JiraFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

pub trait JiraIssueSource {
    fn search<'a>(&'a self, jql: &'a str, top: u32, offset: u32) -> JiraFuture<'a, JiraSearchPage>;
    fn preview<'a>(&'a self, issue_id: &'a str) -> JiraFuture<'a, TrackerIssueOutcome>;
}

impl JiraIssueSource for JiraClient {
    fn search<'a>(&'a self, jql: &'a str, top: u32, offset: u32) -> JiraFuture<'a, JiraSearchPage> {
        Box::pin(self.search_issues_page(jql, top, offset))
    }

    fn preview<'a>(&'a self, issue_id: &'a str) -> JiraFuture<'a, TrackerIssueOutcome> {
        Box::pin(self.issue_preview(issue_id))
    }
}

pub async fn jira_read_with_source(
    query: JiraIssueRead,
    source: &impl JiraIssueSource,
) -> Result<JiraIssueReadOutcome, Error> {
    match query {
        JiraIssueRead::List { project_key, offset } => {
            issue_tracker::validate_prefix(&project_key)?;
            let jql = format!("project = {project_key} {JIRA_LIST_FILTER}");
            let (issues, has_more) =
                source.search(&jql, providers::jira::JIRA_PAGE_SIZE, offset).await?;
            Ok(JiraIssueReadOutcome::Page { issues, offset, has_more })
        }
        JiraIssueRead::Show { issue_id } => {
            issue_tracker::validate_issue_id(&issue_id)?;
            Ok(JiraIssueReadOutcome::Issue(source.preview(&issue_id).await?))
        }
        JiraIssueRead::Search { jql, offset } => {
            let (issues, has_more) =
                source.search(&jql, providers::jira::JIRA_PAGE_SIZE, offset).await?;
            Ok(JiraIssueReadOutcome::Page { issues, offset, has_more })
        }
    }
}

pub async fn jira_read_impl(
    service: &TrackerService,
    connection_id: &str,
    query: JiraIssueRead,
) -> Result<JiraIssueReadOutcome, Error> {
    let connection = require_connection_impl(service, connection_id).await?;
    if connection.source != TrackerSource::Jira {
        return Err(invalid(JIRA_CONNECTION_REQUIRED));
    }
    let client = JiraClient::from_keychain(&connection)?
        .ok_or(Error::MissingCredential { host: connection.base_url, username: None })?;
    jira_read_with_source(query, &client).await
}

pub async fn jira_action_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_id: String,
    action: JiraIssueAction,
    admitted: F,
) -> Result<Vec<IssueTransition>, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error>,
{
    let prefix = issue_prefix(&issue_id)?;
    let _edit = service.edits.lock().await;
    let candidates = admitted(Arc::clone(&service.store), repo_path.clone()).await?;
    let relevant =
        candidates.into_iter().filter(|binding| binding.connection_id == connection_id).collect();
    let verified = service.verify_detected_bindings(&repo_path, relevant, false).await?;
    let connection =
        service.connection_for_prefix(&verified.bindings, &connection_id, prefix).await?;
    match action {
        JiraIssueAction::Transitions => {
            service.issue_transitions(connection, issue_id).await.map_err(E::from)
        }
        JiraIssueAction::Transition(id) => {
            service.issue_transition(connection, issue_id, id).await?;
            service.invalidate_connection(&connection_id).await?;
            Ok(Vec::new())
        }
        JiraIssueAction::Comment(body) => {
            let client = jira_write_client(&connection)?;
            client.comment(&issue_id, &body).await?;
            service.invalidate_connection(&connection_id).await?;
            Ok(Vec::new())
        }
        JiraIssueAction::RemotePrLink { url, title } => {
            let client = jira_write_client(&connection)?;
            client.remote_pr_link(&issue_id, &url, &title).await?;
            service.invalidate_connection(&connection_id).await?;
            Ok(Vec::new())
        }
    }
}

fn jira_write_client(connection: &TrackerConnection) -> Result<JiraClient, Error> {
    if connection.source != TrackerSource::Jira {
        return Err(invalid(JIRA_CONNECTION_REQUIRED));
    }
    JiraClient::from_keychain(connection)?.ok_or_else(|| Error::MissingCredential {
        host: connection.base_url.clone(),
        username: None,
    })
}

pub enum TrackerWrite {
    Comment { issue_id: String, body: String },
    Fields { issue_id: String, update: TrackerFieldUpdate },
    Work { issue_id: String, duration: String, text: Option<String> },
    Link { issue_id: String, link: TrackerLinkType, target: String },
    Create(NewTrackerIssue),
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TrackerWriteOutcome {
    Applied,
    Created { issue_id: String },
}

impl TrackerWrite {
    fn verb(&self) -> &'static str {
        match self {
            Self::Comment { .. } => COMMENT_VERB,
            Self::Fields { .. } => FIELDS_VERB,
            Self::Work { .. } => WORK_VERB,
            Self::Link { .. } => LINK_VERB,
            Self::Create(_) => CREATE_VERB,
        }
    }
}

pub async fn tracker_write_impl(
    service: &TrackerService,
    connection_id: &str,
    write: TrackerWrite,
) -> Result<TrackerWriteOutcome, Error> {
    let connection = require_connection_impl(service, connection_id).await?;
    let outcome = match (connection.source, write) {
        (TrackerSource::Jira, write) => {
            return Err(Error::TrackerWriteUnsupported {
                tracker: JIRA_TRACKER_NAME,
                verb: write.verb(),
            });
        }
        (TrackerSource::YouTrack, write) => {
            let client = service.client(&connection)?.ok_or_else(|| Error::MissingCredential {
                host: connection.base_url.clone(),
                username: None,
            })?;
            youtrack_write(&client, write).await?
        }
    };
    service.invalidate_connection(connection_id).await?;
    Ok(outcome)
}

async fn youtrack_write(
    client: &TrackerClient,
    write: TrackerWrite,
) -> Result<TrackerWriteOutcome, Error> {
    match write {
        TrackerWrite::Comment { issue_id, body } => client.add_comment(&issue_id, &body).await?,
        TrackerWrite::Fields { issue_id, update } => {
            client.update_issue_fields(&issue_id, &update).await?
        }
        TrackerWrite::Work { issue_id, duration, text } => {
            client.log_work(&issue_id, &duration, text.as_deref()).await?
        }
        TrackerWrite::Link { issue_id, link, target } => {
            client.link_issues(&issue_id, link, &target).await?
        }
        TrackerWrite::Create(issue) => {
            let issue_id = client.create_issue(&issue).await?;
            return Ok(TrackerWriteOutcome::Created { issue_id });
        }
    }
    Ok(TrackerWriteOutcome::Applied)
}

pub async fn asset_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_id: String,
    asset_id: String,
    admitted: F,
) -> Result<Vec<u8>, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error>,
{
    let prefix = issue_prefix(&issue_id)?;
    let client = {
        let _edit = service.edits.lock().await;
        let bindings = admitted(Arc::clone(&service.store), repo_path).await?;
        let connection = service.connection_for_prefix(&bindings, &connection_id, prefix).await?;
        service.client(&connection)?.ok_or_else(|| Error::Provider {
            provider: TRACKER_PROVIDER.to_owned(),
            detail: ISSUE_IMAGES_SIGN_IN.to_owned(),
        })?
    };
    Ok(client.asset(&issue_id, &asset_id).await?)
}
