use std::collections::{BTreeSet, HashMap};

use providers::contract::identity::{ProviderInstance, RepositoryLocator};
use providers::contract::time::SystemClock;
use shared_errors::Error;
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::provider::{ProviderAccountListing, ProviderKind};
use shared_types::pull_request_inbox::{
    PrInboxAccountState, PrInboxAccountStatus, PrInboxBucket, PrInboxFilter, PrInboxListRequest,
    PrInboxPage, PrInboxPollOutcome, PrInboxRow, PrInboxStaleReason, PrInboxStateCounts,
    PrInboxSyncSummary,
};
use shared_types::{PR_INBOX_LIST_LIMIT, PrQueryState, PrTeamMembershipStatus};

use crate::notifications::{PullRequestFact, PullRequestScan};
use crate::pr_fact_refresh::FactRefreshEmitter;
use crate::provider_commands::{
    account_instance, change_request_browser_url, repository_browser_url,
};
use crate::provider_environment::ProviderEnvironment;
use crate::provider_restore::ProviderRestoreOutcome;
use crate::provider_service::ProviderService;
use crate::pull_request_inbox::{
    INVALID_PAGE_CODE, list_pull_request_inbox_service, poll_pull_request_inbox_refreshing_facts,
    revalidate_pull_request_inbox_refreshing_facts, sweep_pull_request_inbox_refreshing_facts,
};
use crate::pull_request_inbox_watch::PrInboxWatchSink;

pub const DASHBOARD_PULL_REQUEST_FETCH_LIMIT: u32 = PR_INBOX_LIST_LIMIT;
pub const DASHBOARD_PULL_REQUEST_BUCKETS: [PrInboxBucket; 2] =
    [PrInboxBucket::ReviewRequested, PrInboxBucket::Authored];
pub const DASHBOARD_PULL_REQUEST_INCLUDES_DRAFTS: bool = true;
pub const DASHBOARD_ACCOUNT_LOGIN_MIN_ACCOUNTS: usize = 2;

const PAGE_BUCKET_MISMATCH: &str = "dashboard inbox page belongs to another bucket";
const PULL_REQUEST_NUMBER_INVALID: &str = "dashboard pull request number is not positive";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DashboardPullRequestFilter {
    #[default]
    All,
    ReviewRequested,
    Authored,
}

impl DashboardPullRequestFilter {
    pub const ORDERED: [Self; 3] = [Self::All, Self::ReviewRequested, Self::Authored];

    pub fn includes(self, bucket: PrInboxBucket) -> bool {
        match self {
            Self::All => true,
            Self::ReviewRequested => bucket == PrInboxBucket::ReviewRequested,
            Self::Authored => bucket == PrInboxBucket::Authored,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DashboardInboxFailure {
    Authentication,
    Offline,
    RefreshStalled,
    InvalidPage,
    PageLimitReached,
    Provider,
    Other,
}

impl From<&PrInboxStaleReason> for DashboardInboxFailure {
    fn from(reason: &PrInboxStaleReason) -> Self {
        match reason {
            PrInboxStaleReason::Authentication => Self::Authentication,
            PrInboxStaleReason::Offline => Self::Offline,
            PrInboxStaleReason::RefreshStalled => Self::RefreshStalled,
            PrInboxStaleReason::InvalidPage => Self::InvalidPage,
            PrInboxStaleReason::Provider(failure) if failure.code == INVALID_PAGE_CODE => {
                Self::InvalidPage
            }
            PrInboxStaleReason::PageCap => Self::PageLimitReached,
            PrInboxStaleReason::RateLimited { .. } | PrInboxStaleReason::Provider(_) => {
                Self::Provider
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DashboardPullRequestNotice {
    Reconnect,
    NeverSynced,
    Incomplete(DashboardInboxFailure),
    RateLimited { reset_at: Option<i64> },
    Truncated,
    TeamUnavailable,
    TeamCurrent { teams: usize },
    TeamRefreshed { teams: usize },
}

impl DashboardPullRequestNotice {
    pub fn is_informational(self) -> bool {
        matches!(
            self,
            Self::TeamCurrent { .. } | Self::TeamRefreshed { .. } | Self::RateLimited { .. }
        )
    }
}

fn stale_notice(reason: &PrInboxStaleReason) -> DashboardPullRequestNotice {
    match reason {
        PrInboxStaleReason::RateLimited { reset_at } => {
            DashboardPullRequestNotice::RateLimited { reset_at: *reset_at }
        }
        other => DashboardPullRequestNotice::Incomplete(other.into()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DashboardPullRequestAccount {
    Connected { login: String, web_url: String },
    Unavailable { web_url: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardPullRequestRow {
    pub number: u64,
    pub updated_at: Option<i64>,
    pub account: DashboardPullRequestAccount,
    pub repository_web_url: Option<String>,
    pub inbox_row: PrInboxRow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardAccountNotice {
    pub connection_id: String,
    pub login: Option<String>,
    pub notice: DashboardPullRequestNotice,
    pub cause: Option<String>,
    pub failed_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardPullRequestGroup {
    pub bucket: PrInboxBucket,
    pub rows: Vec<DashboardPullRequestRow>,
    pub has_more: bool,
    pub notice: Option<DashboardPullRequestNotice>,
    pub account_notices: Vec<DashboardAccountNotice>,
}

impl DashboardPullRequestGroup {
    pub fn shows_empty_line(&self) -> bool {
        self.rows.is_empty() && self.notice.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardAccountIdentity {
    pub kind: ProviderKind,
    pub login: String,
}

#[derive(Debug, Clone)]
pub enum HiddenByFilter {
    NotFiltered,
    Count(usize),
    Unavailable(Error),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DashboardPullRequestCounts {
    pub all: usize,
    pub review_requested: usize,
    pub authored: usize,
}

impl DashboardPullRequestCounts {
    pub fn of(self, filter: DashboardPullRequestFilter) -> usize {
        match filter {
            DashboardPullRequestFilter::All => self.all,
            DashboardPullRequestFilter::ReviewRequested => self.review_requested,
            DashboardPullRequestFilter::Authored => self.authored,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DashboardPullRequests {
    pub counts: DashboardPullRequestCounts,
    pub state_counts: PrInboxStateCounts,
    pub groups: Vec<DashboardPullRequestGroup>,
    pub account_identities: HashMap<String, DashboardAccountIdentity>,
    pub shows_account_login: bool,
    pub accounts_exist: bool,
    pub needs_initial_sweep: bool,
    pub complete_since: Option<i64>,
    pub hidden_by_filter: HiddenByFilter,
}

impl DashboardPullRequests {
    pub fn build(
        review_requested: PrInboxPage,
        authored: PrInboxPage,
        hidden_by_filter: HiddenByFilter,
        listing: &ProviderAccountListing,
    ) -> Result<Self, Error> {
        let directory = AccountDirectory::new(listing)?;
        let counts = DashboardPullRequestCounts {
            all: review_requested.all_count,
            review_requested: review_requested.review_requested_count,
            authored: review_requested.authored_count,
        };
        let state_counts = review_requested.state_counts;
        let pages = [review_requested, authored];
        let needs_initial_sweep = needs_initial_sweep(&pages);
        let complete_since = complete_since(&pages);
        let groups = DASHBOARD_PULL_REQUEST_BUCKETS
            .into_iter()
            .zip(pages)
            .map(|(bucket, page)| build_group(bucket, page, &directory, accounts_exist(listing)))
            .collect::<Result<Vec<_>, Error>>()?;
        let account_identities = listing
            .accounts
            .iter()
            .map(|account| {
                (
                    account.provider_account_id.clone(),
                    DashboardAccountIdentity { kind: account.kind, login: account.login.clone() },
                )
            })
            .collect();
        Ok(Self {
            counts,
            state_counts,
            groups,
            account_identities,
            shows_account_login: listing.accounts.len() >= DASHBOARD_ACCOUNT_LOGIN_MIN_ACCOUNTS,
            accounts_exist: accounts_exist(listing),
            needs_initial_sweep,
            complete_since,
            hidden_by_filter,
        })
    }

    pub fn groups_for(
        &self,
        filter: DashboardPullRequestFilter,
    ) -> impl Iterator<Item = &DashboardPullRequestGroup> {
        self.groups.iter().filter(move |group| filter.includes(group.bucket))
    }
}

pub fn dashboard_default_filter() -> PrInboxFilter {
    PrInboxFilter { query: None, include_drafts: DASHBOARD_PULL_REQUEST_INCLUDES_DRAFTS }
}

pub fn dashboard_inbox_request(
    bucket: PrInboxBucket,
    state: &PrQueryState,
    filter: &PrInboxFilter,
) -> PrInboxListRequest {
    PrInboxListRequest {
        bucket,
        state: state.clone(),
        filter: filter.clone(),
        offset: 0,
        limit: DASHBOARD_PULL_REQUEST_FETCH_LIMIT,
        provider_account_id: None,
        connection_id: None,
    }
}

pub fn accounts_exist(listing: &ProviderAccountListing) -> bool {
    !listing.accounts.is_empty() || !listing.unavailable.is_empty()
}

pub fn status_notice(
    bucket: PrInboxBucket,
    status: &PrInboxAccountStatus,
) -> Option<DashboardPullRequestNotice> {
    match &status.state {
        PrInboxAccountState::ReconnectRequired => Some(DashboardPullRequestNotice::Reconnect),
        PrInboxAccountState::NeverSynced => Some(DashboardPullRequestNotice::NeverSynced),
        PrInboxAccountState::Failed { reason } => Some(stale_notice(reason)),
        PrInboxAccountState::Truncated => Some(DashboardPullRequestNotice::Truncated),
        PrInboxAccountState::Complete
        | PrInboxAccountState::Partial
        | PrInboxAccountState::CredentialPending => {
            team_notice(bucket, status).or_else(|| team_membership_notice(status))
        }
    }
}

async fn load_dashboard_bucket(
    environment: &ProviderEnvironment,
    state: &PrQueryState,
    filter: &PrInboxFilter,
    bucket: PrInboxBucket,
    retained: usize,
) -> Result<PrInboxPage, Error> {
    let mut request = dashboard_inbox_request(bucket, state, filter);
    let mut page = list_pull_request_inbox_service(
        environment.provider(),
        environment.store(),
        request.clone(),
        &SystemClock,
    )
    .await?;
    while page.truncated && page.items.len() < retained {
        request.offset = page.items.len();
        let next = list_pull_request_inbox_service(
            environment.provider(),
            environment.store(),
            request.clone(),
            &SystemClock,
        )
        .await?;
        page.items.extend(next.items);
        page.truncated = next.truncated;
    }
    Ok(page)
}

pub async fn load_pull_request_scan(
    environment: &ProviderEnvironment,
) -> Result<PullRequestScan, Error> {
    let filter = dashboard_default_filter();
    let mut scan = PullRequestScan::default();
    let mut unsynced = BTreeSet::new();
    for bucket in DASHBOARD_PULL_REQUEST_BUCKETS {
        let page =
            load_dashboard_bucket(environment, &PrQueryState::Open, &filter, bucket, 0).await?;
        scan.truncated |= page.truncated;
        for status in page.accounts {
            let Some(account) = status.provider_account_id else {
                continue;
            };
            if status.last_complete_at.is_some() {
                scan.synced_accounts.insert(account);
            } else {
                unsynced.insert(account);
            }
        }
        for row in page.items {
            let number = u64::try_from(row.pull_request.number).map_err(|_| Error::Validation {
                reason: PULL_REQUEST_NUMBER_INVALID.to_owned(),
            })?;
            scan.facts.push(PullRequestFact {
                identity: ProviderPrIdentity {
                    provider_account_id: row.provider_account_id,
                    repository_remote_id: row.repository_remote_id,
                    remote_pull_request_id: row.pull_request.remote_pull_request_id,
                },
                provider_kind: row.provider_kind,
                repository: row.repository_full_path,
                number,
                title: row.pull_request.title,
                authored: bucket == PrInboxBucket::Authored,
                review_requested: bucket == PrInboxBucket::ReviewRequested,
                checks: row.ci_status,
                head_oid: row.pull_request.head_oid,
                head_branch: row.pull_request.display.head_branch,
                review: row.pull_request.review_decision,
            });
        }
    }
    scan.synced_accounts.retain(|account| !unsynced.contains(account));
    Ok(scan)
}

pub async fn load_dashboard_pull_requests(
    environment: &ProviderEnvironment,
    state: &PrQueryState,
    filter: &PrInboxFilter,
    retained: [usize; 2],
) -> Result<DashboardPullRequests, Error> {
    let review_requested = load_dashboard_bucket(
        environment,
        state,
        filter,
        PrInboxBucket::ReviewRequested,
        retained[0],
    )
    .await?;
    let authored =
        load_dashboard_bucket(environment, state, filter, PrInboxBucket::Authored, retained[1])
            .await?;
    let default_filter = dashboard_default_filter();
    let hidden_by_filter = if *filter == default_filter {
        HiddenByFilter::NotFiltered
    } else {
        match load_dashboard_bucket(environment, state, &default_filter, PrInboxBucket::Authored, 0)
            .await
        {
            Ok(page) => HiddenByFilter::Count(page.all_count.saturating_sub(authored.all_count)),
            Err(error) => HiddenByFilter::Unavailable(error),
        }
    };
    let listing = environment.provider().cached_accounts().await?;
    let mut view =
        DashboardPullRequests::build(review_requested, authored, hidden_by_filter, &listing)?;
    link_stored_repositories(environment.provider(), &mut view.groups).await?;
    Ok(view)
}

pub async fn load_dashboard_pull_request_page(
    environment: &ProviderEnvironment,
    state: &PrQueryState,
    filter: &PrInboxFilter,
    bucket: PrInboxBucket,
    offset: usize,
) -> Result<DashboardPullRequestGroup, Error> {
    let mut request = dashboard_inbox_request(bucket, state, filter);
    request.offset = offset;
    let page = list_pull_request_inbox_service(
        environment.provider(),
        environment.store(),
        request,
        &SystemClock,
    )
    .await?;
    let listing = environment.provider().cached_accounts().await?;
    let directory = AccountDirectory::new(&listing)?;
    let mut group = build_group(bucket, page, &directory, accounts_exist(&listing))?;
    link_stored_repositories(environment.provider(), std::slice::from_mut(&mut group)).await?;
    Ok(group)
}

async fn link_stored_repositories(
    provider: &ProviderService,
    groups: &mut [DashboardPullRequestGroup],
) -> Result<(), Error> {
    let mut rows = groups.iter().flat_map(|group| &group.rows);
    if rows.all(|row| row.repository_web_url.is_some()) {
        return Ok(());
    }
    let instances = provider.stored_instances().await?;
    for row in groups.iter_mut().flat_map(|group| &mut group.rows) {
        if row.repository_web_url.is_none()
            && let Some(instance) = instances.get(&row.inbox_row.connection_id)
        {
            match RepositoryLocator::parse(&row.inbox_row.repository_full_path)
                .and_then(|locator| repository_browser_url(instance, &locator))
            {
                Ok(url) => row.repository_web_url = Some(url),
                Err(error) => {
                    tracing::warn!(code = error.code(), "a pull request row gives no link");
                }
            }
        }
    }
    Ok(())
}

pub async fn restore_dashboard_accounts(
    environment: &ProviderEnvironment,
    emit: FactRefreshEmitter,
) -> Result<ProviderRestoreOutcome, Error> {
    let provider = environment.provider();
    let outcome = provider.restore_once().await?;
    if let ProviderRestoreOutcome::Restored(listing) = &outcome {
        provider.enqueue_fact_refreshes_for_listing(listing, emit).await;
    }
    Ok(outcome)
}

pub async fn sweep_dashboard_pull_requests(
    environment: &ProviderEnvironment,
    emit: FactRefreshEmitter,
) -> Result<PrInboxSyncSummary, Error> {
    sweep_pull_request_inbox_refreshing_facts(
        environment.provider(),
        environment.store(),
        environment.inbox_gate(),
        &SystemClock,
        emit,
    )
    .await
}

pub async fn revalidate_dashboard_pull_requests(
    environment: &ProviderEnvironment,
    emit: FactRefreshEmitter,
) -> Result<PrInboxSyncSummary, Error> {
    revalidate_pull_request_inbox_refreshing_facts(
        environment.provider(),
        environment.store(),
        environment.inbox_gate(),
        &SystemClock,
        emit,
    )
    .await
}

pub async fn poll_dashboard_pull_requests(
    environment: &ProviderEnvironment,
    sink: &PrInboxWatchSink,
    emit: FactRefreshEmitter,
) -> Result<PrInboxPollOutcome, Error> {
    poll_pull_request_inbox_refreshing_facts(
        environment.provider(),
        environment.store(),
        environment.inbox_gate(),
        sink,
        &SystemClock,
        emit,
    )
    .await
}

struct DirectoryAccount {
    login: String,
    instance: ProviderInstance,
}

struct AccountDirectory {
    accounts: HashMap<String, DirectoryAccount>,
}

impl AccountDirectory {
    fn new(listing: &ProviderAccountListing) -> Result<Self, Error> {
        let accounts = listing
            .accounts
            .iter()
            .map(|account| {
                let instance = account_instance(account)?;
                let login = account.login.clone();
                Ok((account.connection_id.clone(), DirectoryAccount { login, instance }))
            })
            .collect::<Result<HashMap<_, _>, Error>>()?;
        Ok(Self { accounts })
    }

    fn login(&self, connection_id: &str) -> Option<String> {
        self.account(connection_id).map(|account| account.login.clone())
    }

    fn sibling_url(&self, row: &PrInboxRow, number: u64) -> Result<Option<String>, Error> {
        let locator = RepositoryLocator::parse(&row.repository_full_path)?;
        self.accounts
            .values()
            .map(|account| &account.instance)
            .find(|instance| {
                instance.kind() == row.provider_kind
                    && instance.web_origin().host() == row.provider_host
            })
            .map(|instance| change_request_browser_url(instance, &locator, number))
            .transpose()
    }

    fn account(&self, connection_id: &str) -> Option<&DirectoryAccount> {
        self.accounts.get(connection_id)
    }
}

fn bucket_statuses(page: &PrInboxPage) -> impl Iterator<Item = &PrInboxAccountStatus> {
    page.accounts
        .iter()
        .filter(|status| status.bucket.is_none() || status.bucket == Some(page.bucket))
}

fn team_notice(
    bucket: PrInboxBucket,
    status: &PrInboxAccountStatus,
) -> Option<DashboardPullRequestNotice> {
    let team_missing = matches!(
        status.team_membership,
        Some(PrTeamMembershipStatus::Unavailable { .. })
            | Some(PrTeamMembershipStatus::RefreshFailed { .. })
    );
    (bucket == PrInboxBucket::ReviewRequested && team_missing)
        .then_some(DashboardPullRequestNotice::TeamUnavailable)
}

fn team_membership_notice(status: &PrInboxAccountStatus) -> Option<DashboardPullRequestNotice> {
    match status.team_membership {
        Some(PrTeamMembershipStatus::Current { teams, .. }) => {
            Some(DashboardPullRequestNotice::TeamCurrent { teams })
        }
        Some(PrTeamMembershipStatus::Refreshed { teams }) => {
            Some(DashboardPullRequestNotice::TeamRefreshed { teams })
        }
        _ => None,
    }
}

fn page_notice(page: &PrInboxPage, accounts_exist: bool) -> Option<DashboardPullRequestNotice> {
    let statuses: Vec<&PrInboxAccountStatus> = bucket_statuses(page).collect();
    let any_state = |predicate: fn(&PrInboxAccountState) -> bool| {
        statuses.iter().any(|status| predicate(&status.state))
    };
    if any_state(|state| matches!(state, PrInboxAccountState::ReconnectRequired)) {
        return Some(DashboardPullRequestNotice::Reconnect);
    }
    if any_state(|state| matches!(state, PrInboxAccountState::NeverSynced)) {
        return Some(DashboardPullRequestNotice::NeverSynced);
    }
    if statuses.is_empty() {
        return accounts_exist
            .then_some(DashboardPullRequestNotice::Incomplete(DashboardInboxFailure::Other));
    }
    let failure = statuses.iter().find_map(|status| match &status.state {
        PrInboxAccountState::Failed { reason } => Some(stale_notice(reason)),
        _ => None,
    });
    if let Some(notice) = failure {
        return Some(notice);
    }
    if page.truncated || any_state(|state| matches!(state, PrInboxAccountState::Truncated)) {
        return Some(DashboardPullRequestNotice::Truncated);
    }
    statuses.iter().find_map(|status| team_notice(page.bucket, status))
}

fn complete_since(pages: &[PrInboxPage]) -> Option<i64> {
    let statuses = pages.iter().flat_map(|page| page.accounts.iter());
    let completed = statuses.map(|status| status.last_complete_at).collect::<Option<Vec<_>>>()?;
    completed.into_iter().min()
}

fn needs_initial_sweep(pages: &[PrInboxPage]) -> bool {
    let mut statuses = pages.iter().flat_map(|page| page.accounts.iter()).peekable();
    statuses.peek().is_none()
        || statuses.any(|status| {
            matches!(
                status.state,
                PrInboxAccountState::Failed { reason: PrInboxStaleReason::RefreshStalled }
            ) || (status.last_complete_at.is_none()
                && !matches!(
                    status.state,
                    PrInboxAccountState::ReconnectRequired | PrInboxAccountState::CredentialPending
                ))
        })
}

fn build_group(
    bucket: PrInboxBucket,
    page: PrInboxPage,
    directory: &AccountDirectory,
    accounts_exist: bool,
) -> Result<DashboardPullRequestGroup, Error> {
    if page.bucket != bucket {
        return Err(Error::Validation { reason: PAGE_BUCKET_MISMATCH.to_owned() });
    }
    let has_more = page.truncated;
    let notice = page_notice(&page, accounts_exist);
    let account_notices = bucket_statuses(&page)
        .filter_map(|status| {
            status_notice(bucket, status).map(|notice| DashboardAccountNotice {
                connection_id: status.connection_id.clone(),
                login: directory.login(&status.connection_id),
                notice,
                failed_at: status.failed_at,
                cause: match &status.state {
                    PrInboxAccountState::Failed { reason: PrInboxStaleReason::Provider(cause) } => {
                        Some(cause.message.clone())
                    }
                    _ => None,
                },
            })
        })
        .collect();
    let rows = page
        .items
        .into_iter()
        .map(|row| build_row(row, directory))
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(DashboardPullRequestGroup { bucket, rows, has_more, notice, account_notices })
}

fn build_row(
    row: PrInboxRow,
    directory: &AccountDirectory,
) -> Result<DashboardPullRequestRow, Error> {
    let number = u64::try_from(row.pull_request.number)
        .map_err(|_| Error::Validation { reason: PULL_REQUEST_NUMBER_INVALID.to_owned() })?;
    let (account, repository_web_url) = match directory.account(&row.connection_id) {
        Some(directory_account) => {
            let instance = &directory_account.instance;
            let locator = RepositoryLocator::parse(&row.repository_full_path)?;
            (
                DashboardPullRequestAccount::Connected {
                    login: directory_account.login.clone(),
                    web_url: change_request_browser_url(instance, &locator, number)?,
                },
                Some(repository_browser_url(instance, &locator)?),
            )
        }
        None => (
            DashboardPullRequestAccount::Unavailable {
                web_url: directory.sibling_url(&row, number)?,
            },
            None,
        ),
    };
    Ok(DashboardPullRequestRow {
        number,
        updated_at: row.pull_request.provider_updated_at.filter(|updated| *updated > 0),
        account,
        repository_web_url,
        inbox_row: row,
    })
}
