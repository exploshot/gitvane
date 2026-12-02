use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use syn::visit::Visit;

use gitvane_core::provider_adapter::sync_pull_requests_with_source;
use gitvane_core::pull_request_sync::{
    MAX_SYNC_PAGE_COUNT, MAX_SYNC_REVISION_RESTARTS, PARTIAL_SYNC_STALL_BOUND_SECONDS,
    PROVIDER_FAILURE_CODE, PROVIDER_RESPONSE_FAILURE_CODE, PullRequestPageSource,
    UNCLASSIFIED_FAILURE_MESSAGE, classify_error_to_sync_failure, map_observation,
    map_pull_request_state, map_reviewer_kind, map_reviewer_state, partial_sync_in_progress,
    sync_pull_requests,
};
use gitvane_core::pull_request_teams::TeamMembershipSource;
use gitvane_core::pull_requests::list_cached_pull_requests_for_scope;
use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
        RepositoryIdentity, RepositoryLocator,
    },
    sync::{
        FullDatabaseId, PullRequestLabel, PullRequestReviewDecision, PullRequestReviewer,
        PullRequestReviewerKind, PullRequestReviewerState, PullRequestSyncCursor,
        PullRequestSyncItem, PullRequestSyncPage, PullRequestSyncState,
    },
    time::{Clock, SleepFuture, Sleeper, Timestamp},
};
use providers::github::GithubAdapter;
use providers::gitlab::GitlabAdapter;
use providers::transport::jitter::Jitter;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::RateLimit;
use providers::transport::rate_limit::RateLimitLedger;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, TransportResult,
};
use reqwest::header::HeaderMap;
use reqwest::{Request, StatusCode};
use shared_errors::ERROR_CODES;
use shared_errors::{DispatchPhase, Error, Result};
use shared_types::PrSyncSummary as PrSyncSummaryDto;
use shared_types::{ViewerTeams, ViewerTeamsOutcome};
use store::{
    CredentialReference, MAX_PULL_REQUEST_SYNC_FAILURE_CODE_BYTES, ProviderAccountRecord,
    ProviderRepositoryRecord, PullRequestPage, PullRequestReviewerKind as StoreReviewerKind,
    PullRequestReviewerState as StoreReviewerState, PullRequestState, PullRequestSyncFailure,
    PullRequestSyncScope, PullRequestSyncStatus, RecordId, SqlStore, StoredDeployment,
    StoredProviderKind, open_app_sql_store,
};
use tempfile::TempDir;

const OID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const BASE_TIMESTAMP: i64 = 1_700_000_000;
const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const ACCOUNT_LOGIN: &str = "octocat";
const REMOTE_CONNECT_CODE_PREFIX: &str = "remote_connect_";
const REMOTE_PROTOCOL_FAILURE_CODE_COUNT: usize = 8;
const SETTINGS_EDIT_VARIANT: &str = "SettingsEdit";
const PRIMARY_CLEANUP_VARIANT: &str = "PrimaryCleanup";
const TRANSPARENT_ERROR_VARIANT: &str = "Dispatch";
const DYNAMIC_REMOTE_CALL_VARIANT: &str = "RemoteCall";
const CAUSE_SPLIT_ERROR_VARIANT: &str = "Transport";
const PROVIDER_RESPONSE_VARIANT: &str = "ProviderResponse";
const PROVIDER_RESPONSE_ARM_PREFIX: &str = "Error::ProviderResponse {";
const TRANSPORT_CAUSE_ENUM: &str = "TransportCause";
const RATE_LIMIT_RETRY_AFTER_SECONDS: i64 = 60;
const RATE_LIMITED_REPLY_COUNT: i64 = 3;
const EXPECTED_GIT_FAILURE_CODE: &str = "git";
const EXPECTED_LEASE_SETTLEMENT_FAILURE_CODE: &str = "lease_settlement";
const EXPECTED_STORE_FAILURE_CODE: &str = "store";
const EXPECTED_MIGRATION_FAILURE_CODE: &str = "migration";

#[test]
fn sync_failure_classification_preserves_typed_causes_and_redacts_unclassified_details() {
    let authentication = Error::Authentication { host: "github.com".to_owned(), username: None };
    assert_eq!(
        classify_error_to_sync_failure(&authentication),
        PullRequestSyncFailure::Authentication
    );

    let transport = Error::Transport {
        host: "github.com".to_owned(),
        username: None,
        cause: shared_errors::TransportCause::Other,
    };
    assert_eq!(classify_error_to_sync_failure(&transport), PullRequestSyncFailure::Offline);

    let validation = Error::Validation { reason: "invalid cursor".to_owned() };
    assert_eq!(classify_error_to_sync_failure(&validation), PullRequestSyncFailure::InvalidPage);

    let rate_limited = Error::RateLimited {
        provider: "github".to_owned(),
        detail: "retry later".to_owned(),
        reset_at: None,
    };
    assert_eq!(
        classify_error_to_sync_failure(&rate_limited),
        PullRequestSyncFailure::RateLimited { reset_at: None }
    );

    let provider_response = Error::ProviderResponse {
        provider: "github".to_owned(),
        status_code: 503,
        detail: "service unavailable".to_owned(),
    };
    assert_eq!(
        classify_error_to_sync_failure(&provider_response),
        PullRequestSyncFailure::provider(
            PROVIDER_RESPONSE_FAILURE_CODE,
            Some(503),
            "provider 'github' returned HTTP 503: service unavailable",
        )
    );
    let provider =
        Error::Provider { provider: "github".to_owned(), detail: "service unavailable".to_owned() };
    assert_eq!(
        classify_error_to_sync_failure(&provider),
        PullRequestSyncFailure::provider(
            PROVIDER_FAILURE_CODE,
            None,
            "provider 'github' request failed: service unavailable",
        )
    );

    let sensitive_detail = "/private/repository/.git/config token=secret";
    let unclassified = Error::Git { operation: "fetch", detail: sensitive_detail.to_owned() };
    let failure = classify_error_to_sync_failure(&unclassified);
    assert_eq!(
        failure,
        PullRequestSyncFailure::provider(
            EXPECTED_GIT_FAILURE_CODE,
            None,
            UNCLASSIFIED_FAILURE_MESSAGE,
        )
    );
    assert!(
        !failure.provider_cause().expect("unclassified cause").message().contains(sensitive_detail)
    );

    let settlement = Error::LeaseSettlement {
        operation: "repository_mutation",
        primary: Box::new(Error::Git {
            operation: "primary_operation",
            detail: "/private/repository/.git/config token=primary".to_owned(),
        }),
        cleanup: Box::new(Error::Git {
            operation: "cleanup_operation",
            detail: "/private/repository/.git/config token=cleanup".to_owned(),
        }),
    };
    let settlement_failure = classify_error_to_sync_failure(&settlement);
    assert_eq!(
        settlement_failure,
        PullRequestSyncFailure::provider(
            EXPECTED_LEASE_SETTLEMENT_FAILURE_CODE,
            None,
            UNCLASSIFIED_FAILURE_MESSAGE,
        )
    );
    let cause = settlement_failure.provider_cause().expect("unclassified cause");
    assert!(!cause.message().contains("token=primary"));
    assert!(!cause.message().contains("token=cleanup"));
}

#[test]
fn unclassified_sync_failures_expose_variant_codes_without_details() {
    let sensitive_detail = "/private/repository/.git/config token=secret";
    let cases = [
        Error::Store {
            operation: "read",
            table: "pull_request_sync_state".to_owned(),
            detail: sensitive_detail.to_owned(),
        },
        Error::Git { operation: "fetch", detail: sensitive_detail.to_owned() },
        Error::Migration { version_found: 1, version_expected: 2 },
    ];
    let expected_codes =
        [EXPECTED_STORE_FAILURE_CODE, EXPECTED_GIT_FAILURE_CODE, EXPECTED_MIGRATION_FAILURE_CODE];
    assert_eq!(cases.len(), expected_codes.len());
    assert!(!cases.is_empty());
    for (error, expected_code) in cases.iter().zip(expected_codes) {
        let failure = classify_error_to_sync_failure(error);
        let cause = failure.provider_cause().expect("unclassified cause");
        assert_eq!(cause.code(), expected_code);
        assert_eq!(cause.message(), UNCLASSIFIED_FAILURE_MESSAGE);
        assert!(!cause.message().contains(sensitive_detail));
    }
}

#[test]
fn error_codes_are_unique_snake_case_and_within_the_store_label_bound() {
    let source = include_str!("../../crates/shared-errors/src/lib.rs");
    let remote_connect_code_count = remote_connect_code_count();
    let error_variant_count = shared_error_variant_count(source);
    let error_variants = enum_variants(source, "Error");
    assert!(!error_variants.is_empty());
    let split_variants = [
        CAUSE_SPLIT_ERROR_VARIANT,
        "AgentRun",
        "AgentTooling",
        "AgentBus",
        "AgentHistory",
        "Flow",
        "Multiplan",
        SETTINGS_EDIT_VARIANT,
    ];
    for variant in split_variants {
        assert_eq!(error_variants.iter().filter(|candidate| *candidate == variant).count(), 1);
    }
    let repository_loss_variants = ["RepositoryPathUnavailable", "PreviewSourceUnavailable"];
    for variant in repository_loss_variants {
        assert_eq!(error_variants.iter().filter(|candidate| *candidate == variant).count(), 1);
    }
    let shared_worktree_code_variants = ["WorktreeRemoveDirty", "WorktreeRemoveDirtyCounts"];
    for variant in shared_worktree_code_variants {
        // see NGG-1968
        assert_eq!(error_variants.iter().filter(|candidate| *candidate == variant).count(), 1);
    }
    let shared_database_newer_variants = ["PeerDatabaseNewer", "DaemonDatabaseNewer"];
    for variant in shared_database_newer_variants {
        assert_eq!(error_variants.iter().filter(|candidate| *candidate == variant).count(), 1);
    }
    let codeless_delegating_variant_count =
        error_variants.iter().filter(|variant| *variant == PRIMARY_CLEANUP_VARIANT).count();
    assert_eq!(codeless_delegating_variant_count, 1);
    let dynamic_remote_call_count =
        error_variants.iter().filter(|variant| *variant == DYNAMIC_REMOTE_CALL_VARIANT).count();
    assert_eq!(dynamic_remote_call_count, 1);
    let provider_response_variant_count =
        error_variants.iter().filter(|variant| *variant == PROVIDER_RESPONSE_VARIANT).count();
    assert_eq!(provider_response_variant_count, 1);
    let provider_response_code_count = include_str!("../../crates/shared-errors/src/code.rs")
        .matches(PROVIDER_RESPONSE_ARM_PREFIX)
        .count();
    assert!(provider_response_code_count > 1, "ProviderResponse splits the provider code");
    let micro_vm_refused_code_count = include_str!("../../crates/shared-errors/src/code.rs")
        .matches("Error::MicroVmRefused {")
        .count();
    assert!(micro_vm_refused_code_count > 1, "MicroVmRefused splits the microVM code");
    let remote_clone_code_count = include_str!("../../crates/shared-errors/src/code.rs")
        .matches("Error::RemoteClone {")
        .count();
    // see NGG-1974
    assert!(remote_clone_code_count > 1, "RemoteClone splits the clone code");
    let history_index_retry_code_count = include_str!("../../crates/shared-errors/src/code.rs")
        .matches("Error::HistoryIndexRetry {")
        .count();
    assert!(history_index_retry_code_count > 1, "HistoryIndexRetry splits its code");
    let job_cancelled_code_count = include_str!("../../crates/shared-errors/src/code.rs")
        .matches("Error::JobCancelled {")
        .count();
    assert!(job_cancelled_code_count > 1, "JobCancelled splits its code");
    let agent_run_host_code_count = include_str!("../../crates/shared-errors/src/code.rs")
        .matches("Error::AgentRunHostUnavailable {")
        .count();
    assert!(agent_run_host_code_count > 1, "AgentRunHostUnavailable splits the host code");
    let settings_edit_reason_count = enum_variants(
        include_str!("../../crates/shared-errors/src/settings_edit.rs"),
        "SettingsEditRejection",
    )
    .len();
    assert!(settings_edit_reason_count > 1, "SettingsEditRejection splits the settings code");
    let transport_cause_count = enum_variants(source, TRANSPORT_CAUSE_ENUM).len();
    assert!(transport_cause_count > 1, "{TRANSPORT_CAUSE_ENUM} splits the transport code");
    let agent_run_source = include_str!("../../crates/shared-errors/src/agent_run.rs");
    let agent_run_reason_count = enum_variants(agent_run_source, "AgentRunError").len();
    assert!(agent_run_reason_count > 1, "AgentRunError splits the agent run code");
    let agent_tooling_source = include_str!("../../crates/shared-errors/src/agent_tooling.rs");
    let agent_tooling_reason_count =
        enum_variants(agent_tooling_source, "AgentToolingRejection").len();
    assert!(agent_tooling_reason_count > 1, "AgentToolingRejection splits the tooling code");
    let agent_bus_source = include_str!("../../crates/shared-errors/src/agent_bus.rs");
    let agent_bus_reason_count = enum_variants(agent_bus_source, "AgentBusRejection").len();
    assert!(agent_bus_reason_count > 1, "AgentBusRejection splits the agent bus code");
    let agent_history_source = include_str!("../../crates/shared-errors/src/agent_history.rs");
    let agent_history_reason_count =
        enum_variants(agent_history_source, "AgentHistoryRejection").len();
    assert_eq!(agent_history_reason_count, 6);
    let flow_reason_count =
        enum_variants(include_str!("../../crates/shared-errors/src/flow.rs"), "FlowRejection")
            .len();
    assert!(flow_reason_count > 1);
    let multiplan_reason_count = enum_variants(
        include_str!("../../crates/shared-errors/src/multiplan.rs"),
        "MultiplanRejection",
    )
    .len();
    assert!(multiplan_reason_count > 1);
    assert_eq!(
        ERROR_CODES.len(),
        error_variant_count
            - split_variants.len()
            - (repository_loss_variants.len() - 1)
            // see NGG-1968
            - (shared_worktree_code_variants.len() - 1)
            - (shared_database_newer_variants.len() - 1)
            - codeless_delegating_variant_count
            - dynamic_remote_call_count
            - provider_response_variant_count
            + provider_response_code_count
            + micro_vm_refused_code_count
            - 1
            // see NGG-1974
            + remote_clone_code_count
            - 1
            + history_index_retry_code_count
            - 1
            + job_cancelled_code_count
            - 1
            + transport_cause_count
            + agent_run_reason_count
            + agent_tooling_reason_count
            + agent_bus_reason_count
            + agent_history_reason_count
            + flow_reason_count
            + multiplan_reason_count
            + settings_edit_reason_count
            + agent_run_host_code_count
            - 1
            + remote_connect_code_count
            + REMOTE_PROTOCOL_FAILURE_CODE_COUNT
    );
    assert!(!ERROR_CODES.is_empty());
    assert!(ERROR_CODES.contains(&"agent_run_pool_no_accounts"));
    let mut seen = HashSet::new();
    for code in ERROR_CODES {
        assert!(code.len() <= MAX_PULL_REQUEST_SYNC_FAILURE_CODE_BYTES, "{code}");
        assert!(
            code.split('_').all(|part| {
                part.bytes().next().is_some_and(|first| first.is_ascii_lowercase())
                    && part.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            }),
            "{code}"
        );
        assert!(seen.insert(code), "duplicate code: {code}");
    }
}

fn remote_connect_code_count() -> usize {
    let source = include_str!("../../crates/shared-errors/src/remote_connect.rs");
    let parsed = syn::parse_file(source).expect("valid remote connection error source");
    let methods: Vec<_> = parsed
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(implementation)
                if matches!(&*implementation.self_ty, syn::Type::Path(path) if path.path.is_ident("RemoteConnectError")) =>
            {
                Some(implementation)
            }
            _ => None,
        })
        .flat_map(|implementation| implementation.items.iter())
        .filter_map(|item| match item {
            syn::ImplItem::Fn(method) if method.sig.ident == "typed_code_class" => Some(method),
            _ => None,
        })
        .collect();
    assert_eq!(methods.len(), 1);
    let mut codes = RemoteConnectCodeCollector::default();
    codes.visit_block(&methods[0].block);
    assert!(!codes.codes.is_empty());
    let production_codes: HashSet<_> = codes.codes.iter().map(String::as_str).collect();
    assert_eq!(production_codes.len(), codes.codes.len());
    let registered_codes: HashSet<_> = ERROR_CODES
        .iter()
        .copied()
        .filter(|code| code.starts_with(REMOTE_CONNECT_CODE_PREFIX))
        .collect();
    assert_eq!(registered_codes, production_codes);
    production_codes.len()
}

#[derive(Default)]
struct RemoteConnectCodeCollector {
    codes: Vec<String>,
}

impl<'ast> Visit<'ast> for RemoteConnectCodeCollector {
    fn visit_lit_str(&mut self, literal: &'ast syn::LitStr) {
        let value = literal.value();
        if value.starts_with(REMOTE_CONNECT_CODE_PREFIX) {
            self.codes.push(value);
        }
    }
}

fn enum_variants(source: &str, name: &str) -> Vec<String> {
    let parsed = syn::parse_file(source).expect("valid shared-errors source");
    let item = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == name => Some(item),
            _ => None,
        })
        .unwrap_or_else(|| panic!("shared-errors {name} enum exists"));
    item.variants.iter().map(|variant| variant.ident.to_string()).collect()
}

fn shared_error_variant_count(source: &str) -> usize {
    let variants = enum_variants(source, "Error");
    let transparent =
        variants.iter().filter(|variant| *variant == TRANSPARENT_ERROR_VARIANT).count();
    assert_eq!(transparent, 1, "{TRANSPARENT_ERROR_VARIANT} variant exists once");
    let split = variants.iter().filter(|variant| *variant == CAUSE_SPLIT_ERROR_VARIANT).count();
    assert_eq!(split, 1, "{CAUSE_SPLIT_ERROR_VARIANT} variant exists once");
    let count = variants.len() - transparent;
    assert!(count > 0, "empty shared-errors Error enum");
    count
}

#[test]
fn dispatch_wrapped_errors_report_their_source_variant_code() {
    let cases = [
        (Error::Git { operation: "push", detail: "refused".to_owned() }, DispatchPhase::PreSend),
        (Error::Git { operation: "push", detail: "refused".to_owned() }, DispatchPhase::PostSend),
    ];
    assert!(!cases.is_empty());
    for (source, phase) in cases {
        let expected = source.code();
        assert_eq!(expected, EXPECTED_GIT_FAILURE_CODE);
        let wrapped = source.with_dispatch_phase(phase);
        assert!(matches!(wrapped, Error::Dispatch { .. }));
        assert_eq!(wrapped.code(), expected);
        assert_eq!(
            classify_error_to_sync_failure(&wrapped).provider_cause().expect("cause").code(),
            expected
        );
    }
}

struct TestClock(AtomicI64);

impl TestClock {
    fn new(start: i64) -> Self {
        Self(AtomicI64::new(start))
    }
}

impl Clock for TestClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0.fetch_add(1, Ordering::SeqCst))
    }
}

struct ScriptedPageSource {
    scope: AccountScope,
    repo_id: RemoteRepositoryId,
    pages: Mutex<VecDeque<Result<PullRequestSyncPage>>>,
}

impl ScriptedPageSource {
    fn new(
        scope: AccountScope,
        repo_id: RemoteRepositoryId,
        pages: Vec<Result<PullRequestSyncPage>>,
    ) -> Self {
        Self { scope, repo_id, pages: Mutex::new(pages.into()) }
    }
}

impl PullRequestPageSource for ScriptedPageSource {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor> {
        match checkpoint {
            Some(cursor) => PullRequestSyncCursor::next(&self.scope, &self.repo_id, cursor),
            None => Ok(PullRequestSyncCursor::first(&self.scope, &self.repo_id)),
        }
    }

    fn fetch_page(
        &self,
        _cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage>> + Send + '_>> {
        let result = self.pages.lock().unwrap().pop_front().expect("more scripted pages expected");
        Box::pin(async move { result })
    }
}

struct EndlessPageSource {
    scope: AccountScope,
    repo_id: RemoteRepositoryId,
    counter: AtomicUsize,
}

impl EndlessPageSource {
    fn new(scope: AccountScope, repo_id: RemoteRepositoryId) -> Self {
        Self { scope, repo_id, counter: AtomicUsize::new(0) }
    }
}

impl PullRequestPageSource for EndlessPageSource {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor> {
        match checkpoint {
            Some(cursor) => PullRequestSyncCursor::next(&self.scope, &self.repo_id, cursor),
            None => Ok(PullRequestSyncCursor::first(&self.scope, &self.repo_id)),
        }
    }

    fn fetch_page(
        &self,
        _cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage>> + Send + '_>> {
        let index = self.counter.fetch_add(1, Ordering::SeqCst);
        let next_cursor_str = format!("cursor_{index}");
        let next_cursor =
            PullRequestSyncCursor::next(&self.scope, &self.repo_id, &next_cursor_str).unwrap();
        let item = make_test_item(index as i64 + 1, index as u32 + 1, "Infinite PR");
        Box::pin(async move {
            Ok(PullRequestSyncPage {
                items: vec![item],
                next: Some(next_cursor),
                skipped: Vec::new(),
                rate_limit: RateLimit::default(),
            })
        })
    }
}

struct InspectingPageSource {
    scope: AccountScope,
    repo_id: RemoteRepositoryId,
    store: Arc<SqlStore>,
    sync_scope: PullRequestSyncScope,
    page_index: AtomicUsize,
}

impl InspectingPageSource {
    fn new(
        scope: AccountScope,
        repo_id: RemoteRepositoryId,
        store: Arc<SqlStore>,
        sync_scope: PullRequestSyncScope,
    ) -> Self {
        Self { scope, repo_id, store, sync_scope, page_index: AtomicUsize::new(0) }
    }
}

impl PullRequestPageSource for InspectingPageSource {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor> {
        match checkpoint {
            Some(cursor) => PullRequestSyncCursor::next(&self.scope, &self.repo_id, cursor),
            None => Ok(PullRequestSyncCursor::first(&self.scope, &self.repo_id)),
        }
    }

    fn fetch_page(
        &self,
        _cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage>> + Send + '_>> {
        let idx = self.page_index.fetch_add(1, Ordering::SeqCst);
        let store = Arc::clone(&self.store);
        let sync_scope = self.sync_scope.clone();
        let scope = self.scope.clone();
        let repo_id = self.repo_id.clone();
        Box::pin(async move {
            if idx == 0 {
                let next_cursor =
                    PullRequestSyncCursor::next(&scope, &repo_id, "page_2_cursor").unwrap();
                Ok(PullRequestSyncPage {
                    items: vec![make_test_item(101, 1, "Page 1")],
                    next: Some(next_cursor),
                    skipped: Vec::new(),
                    rate_limit: RateLimit::default(),
                })
            } else {
                let intermediate =
                    store.find_pull_request_sync_state(sync_scope).await.unwrap().unwrap();
                assert_eq!(intermediate.status, PullRequestSyncStatus::Partial);
                assert_eq!(intermediate.revision, 1);
                Ok(PullRequestSyncPage {
                    items: vec![make_test_item(102, 2, "Page 2")],
                    next: None,
                    skipped: Vec::new(),
                    rate_limit: RateLimit::default(),
                })
            }
        })
    }
}

struct StaleGenerationPageSource {
    scope: AccountScope,
    repo_id: RemoteRepositoryId,
    store: Arc<SqlStore>,
    sync_scope: PullRequestSyncScope,
}

impl StaleGenerationPageSource {
    fn new(
        scope: AccountScope,
        repo_id: RemoteRepositoryId,
        store: Arc<SqlStore>,
        sync_scope: PullRequestSyncScope,
    ) -> Self {
        Self { scope, repo_id, store, sync_scope }
    }
}

impl PullRequestPageSource for StaleGenerationPageSource {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor> {
        match checkpoint {
            Some(cursor) => PullRequestSyncCursor::next(&self.scope, &self.repo_id, cursor),
            None => Ok(PullRequestSyncCursor::first(&self.scope, &self.repo_id)),
        }
    }

    fn fetch_page(
        &self,
        _cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage>> + Send + '_>> {
        let store = Arc::clone(&self.store);
        let sync_scope = self.sync_scope.clone();
        Box::pin(async move {
            store.begin_pull_request_refresh(sync_scope, BASE_TIMESTAMP + 100).await.unwrap();
            Ok(PullRequestSyncPage {
                items: vec![make_test_item(101, 1, "Stale Page")],
                next: None,
                skipped: Vec::new(),
                rate_limit: RateLimit::default(),
            })
        })
    }
}

struct InterferingPageSource {
    scope: AccountScope,
    repo_id: RemoteRepositoryId,
    store: Arc<SqlStore>,
    sync_scope: PullRequestSyncScope,
    interferences_remaining: AtomicUsize,
    fetches: AtomicUsize,
}

impl InterferingPageSource {
    fn new(
        scope: AccountScope,
        repo_id: RemoteRepositoryId,
        store: Arc<SqlStore>,
        sync_scope: PullRequestSyncScope,
        interferences: usize,
    ) -> Self {
        Self {
            scope,
            repo_id,
            store,
            sync_scope,
            interferences_remaining: AtomicUsize::new(interferences),
            fetches: AtomicUsize::new(0),
        }
    }

    fn takes_interference(&self) -> bool {
        self.interferences_remaining
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| remaining.checked_sub(1))
            .is_ok()
    }
}

impl PullRequestPageSource for InterferingPageSource {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor> {
        match checkpoint {
            Some(cursor) => PullRequestSyncCursor::next(&self.scope, &self.repo_id, cursor),
            None => Ok(PullRequestSyncCursor::first(&self.scope, &self.repo_id)),
        }
    }

    fn fetch_page(
        &self,
        _cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage>> + Send + '_>> {
        let fetch = self.fetches.fetch_add(1, Ordering::SeqCst);
        let interfere = fetch > 0 && self.takes_interference();
        Box::pin(async move {
            if fetch == 0 {
                let next_cursor =
                    PullRequestSyncCursor::next(&self.scope, &self.repo_id, "page_2_cursor")?;
                return Ok(PullRequestSyncPage {
                    items: vec![make_test_item(101, 1, "Page 1")],
                    next: Some(next_cursor),
                    skipped: Vec::new(),
                    rate_limit: RateLimit::default(),
                });
            }
            if interfere {
                let mut records = self
                    .store
                    .list_pull_requests(self.sync_scope.provider_repository_id.clone())
                    .await?;
                let mut record = records.remove(0);
                record.title = format!("Interference {fetch}");
                self.store.upsert_pull_request(record).await?;
            }
            Ok(PullRequestSyncPage {
                items: vec![make_test_item(102, 2, "Page 2")],
                next: None,
                skipped: Vec::new(),
                rate_limit: RateLimit::default(),
            })
        })
    }
}

struct InvalidNextCursorPageSource {
    scope: AccountScope,
    repo_id: RemoteRepositoryId,
}

impl InvalidNextCursorPageSource {
    fn new(scope: AccountScope, repo_id: RemoteRepositoryId) -> Self {
        Self { scope, repo_id }
    }
}

impl PullRequestPageSource for InvalidNextCursorPageSource {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor> {
        match checkpoint {
            Some(cursor) => PullRequestSyncCursor::next(&self.scope, &self.repo_id, cursor),
            None => Ok(PullRequestSyncCursor::first(&self.scope, &self.repo_id)),
        }
    }

    fn fetch_page(
        &self,
        _cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage>> + Send + '_>> {
        let cursor = PullRequestSyncCursor::first(&self.scope, &self.repo_id);
        Box::pin(async move {
            Ok(PullRequestSyncPage {
                items: vec![make_test_item(101, 1, "Invalid Next Cursor Page")],
                next: Some(cursor),
                skipped: Vec::new(),
                rate_limit: RateLimit::default(),
            })
        })
    }
}

fn test_account_scope() -> AccountScope {
    let api_origin = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web_origin = InstanceOrigin::parse("https://github.com").unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api_origin, web_origin);
    let account = AccountId::new("12345").unwrap();
    AccountScope::new(instance, account)
}

fn make_test_item(id: i64, number: u32, title: &str) -> PullRequestSyncItem {
    PullRequestSyncItem {
        full_database_id: FullDatabaseId::parse(&serde_json::json!(id)).unwrap(),
        number,
        title: title.to_owned(),
        state: PullRequestSyncState::Open,
        head_oid: OID_A.to_owned(),
        base_oid: Some(OID_B.to_owned()),
        author: Some("octocat".to_owned()),
        review_decision: Some(PullRequestReviewDecision::Approved),
        labels: vec![PullRequestLabel::new("bug").unwrap()],
        reviewers: None,
        facts: Default::default(),
        display: Default::default(),
        updated_at: Timestamp::from_epoch_seconds(BASE_TIMESTAMP).unwrap(),
    }
}

async fn setup_test_store() -> (TempDir, Arc<SqlStore>, PullRequestSyncScope) {
    let temp_dir = TempDir::new().unwrap();
    let app_data_dir = temp_dir.path().join("app_data");
    let sql_store = Arc::new(open_app_sql_store(&app_data_dir).unwrap());

    let account_id = RecordId::generate().unwrap();
    let repository_id = RecordId::generate().unwrap();

    let account_record = ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "12345".to_owned(),
        credential_reference: CredentialReference::parse("keychain:github.com/test").unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
    };
    sql_store.upsert_provider_account(account_record).await.unwrap();

    let repo_record = ProviderRepositoryRecord {
        id: repository_id.clone(),
        provider_account_id: account_id.clone(),
        remote_repository_id: "42".to_owned(),
        display_name: "org/repo".to_owned(),
        full_path: "org/repo".to_owned(),
    };
    sql_store.upsert_provider_repository(repo_record).await.unwrap();

    let scope = PullRequestSyncScope {
        provider_account_id: account_id,
        provider_repository_id: repository_id,
    };

    (temp_dir, sql_store, scope)
}

#[tokio::test]
async fn a_single_page_refresh_completes_and_records_freshness() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let page = PullRequestSyncPage {
        items: vec![make_test_item(101, 1, "PR 1")],
        next: None,
        skipped: Vec::new(),
        rate_limit: RateLimit::default(),
    };
    let source = ScriptedPageSource::new(provider_scope, repo_id, vec![Ok(page)]);

    let sync_result = sync_pull_requests(&store, &scope, &source, &clock).await;
    assert!(sync_result.is_ok());

    let state = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(state.status, PullRequestSyncStatus::Complete);
    assert!(state.last_page_at.is_some());
    assert!(state.last_complete_at.is_some());
    assert_eq!(state.generation, 1);
    assert_eq!(state.revision, 1);
    assert!(state.failure.is_none());
}

#[tokio::test]
async fn a_synced_summary_and_cached_page_carry_the_registered_provider_account_id() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);
    let expected_account_id = scope.provider_account_id.as_str().to_owned();

    let page = PullRequestSyncPage {
        items: vec![make_test_item(101, 1, "PR 1")],
        next: None,
        skipped: Vec::new(),
        rate_limit: RateLimit::default(),
    };
    let source = ScriptedPageSource::new(provider_scope, repo_id, vec![Ok(page)]);

    let summary = sync_pull_requests_with_source(&store, &scope, &source, &NoViewerTeams, &clock)
        .await
        .unwrap();
    match summary {
        PrSyncSummaryDto::Synced { provider_account_id, .. } => {
            assert_eq!(provider_account_id, expected_account_id);
        }
        PrSyncSummaryDto::Unsupported => {
            panic!("expected a synced summary carrying the account id")
        }
    }

    let response =
        list_cached_pull_requests_for_scope(&store, scope, None, 0, 10, &clock).await.unwrap();
    assert_eq!(response.provider_account_id, expected_account_id);
}

#[tokio::test]
async fn a_multi_page_refresh_advances_the_revision_once_per_page() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let cursor1 = PullRequestSyncCursor::next(&provider_scope, &repo_id, "cursor_1").unwrap();
    let cursor2 = PullRequestSyncCursor::next(&provider_scope, &repo_id, "cursor_2").unwrap();

    let page1 = PullRequestSyncPage {
        items: vec![make_test_item(101, 1, "PR 1")],
        next: Some(cursor1),
        skipped: Vec::new(),
        rate_limit: RateLimit::default(),
    };
    let page2 = PullRequestSyncPage {
        items: vec![make_test_item(102, 2, "PR 2")],
        next: Some(cursor2),
        skipped: Vec::new(),
        rate_limit: RateLimit::default(),
    };
    let page3 = PullRequestSyncPage {
        items: vec![make_test_item(103, 3, "PR 3")],
        next: None,
        skipped: Vec::new(),
        rate_limit: RateLimit::default(),
    };

    let source =
        ScriptedPageSource::new(provider_scope, repo_id, vec![Ok(page1), Ok(page2), Ok(page3)]);
    let sync_result = sync_pull_requests(&store, &scope, &source, &clock).await;
    assert!(sync_result.is_ok());

    let state = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(state.revision, 3);
    assert_eq!(state.status, PullRequestSyncStatus::Complete);
    assert_eq!(state.generation, 1);
}

#[tokio::test]
async fn a_refresh_stays_partial_until_the_last_page() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let source =
        InspectingPageSource::new(provider_scope, repo_id, Arc::clone(&store), scope.clone());
    let sync_result = sync_pull_requests(&store, &scope, &source, &clock).await;
    assert!(sync_result.is_ok());

    let state = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(state.status, PullRequestSyncStatus::Complete);
    assert_eq!(state.revision, 2);
}

#[tokio::test]
async fn a_stale_generation_page_is_refused() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let source =
        StaleGenerationPageSource::new(provider_scope, repo_id, Arc::clone(&store), scope.clone());
    let returned = sync_pull_requests(&store, &scope, &source, &clock).await.unwrap();
    assert_eq!(returned.status, PullRequestSyncStatus::Partial);
    assert_eq!(returned.generation, 2);

    let state = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(state, returned);
}

#[tokio::test]
async fn an_upsert_between_page_ingests_restarts_the_refresh_and_completes() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let repo_id = RemoteRepositoryId::from_number(42);

    let source = InterferingPageSource::new(
        test_account_scope(),
        repo_id,
        Arc::clone(&store),
        scope.clone(),
        MAX_SYNC_REVISION_RESTARTS,
    );
    let state = sync_pull_requests(&store, &scope, &source, &clock).await.unwrap();

    assert_eq!(state.status, PullRequestSyncStatus::Complete);
    assert_eq!(state.generation, i64::try_from(MAX_SYNC_REVISION_RESTARTS).unwrap() + 1);
    let fetches = source.fetches.load(Ordering::SeqCst);
    assert_eq!(fetches, MAX_SYNC_REVISION_RESTARTS + 2);
    let stored = store.list_pull_requests(scope.provider_repository_id.clone()).await.unwrap();
    assert_eq!(stored.len(), 2);
}

#[tokio::test]
async fn repeated_interference_past_the_restart_bound_surfaces_the_typed_error() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let repo_id = RemoteRepositoryId::from_number(42);

    let source = InterferingPageSource::new(
        test_account_scope(),
        repo_id,
        Arc::clone(&store),
        scope.clone(),
        MAX_SYNC_REVISION_RESTARTS + 1,
    );
    let error = sync_pull_requests(&store, &scope, &source, &clock).await.unwrap_err();

    assert!(matches!(error, Error::PullRequestSyncRevisionFenced { .. }), "{error}");
    assert!(error.to_string().contains("revision fence mismatch"));
    assert_eq!(source.fetches.load(Ordering::SeqCst), MAX_SYNC_REVISION_RESTARTS + 2);
    let state = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(state.status, PullRequestSyncStatus::Partial);
}

#[tokio::test]
async fn a_provider_failure_marks_the_refresh_failed_not_partial() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let cursor1 = PullRequestSyncCursor::next(&provider_scope, &repo_id, "cursor_1").unwrap();
    let page1 = PullRequestSyncPage {
        items: vec![make_test_item(101, 1, "PR 1")],
        next: Some(cursor1),
        skipped: Vec::new(),
        rate_limit: RateLimit::default(),
    };

    let provider_err = Error::Provider {
        provider: "github".to_owned(),
        detail: "provider endpoint unavailable".to_owned(),
    };

    let source =
        ScriptedPageSource::new(provider_scope, repo_id, vec![Ok(page1), Err(provider_err)]);
    let sync_result = sync_pull_requests(&store, &scope, &source, &clock).await;
    assert!(sync_result.is_err());

    let state = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(state.status, PullRequestSyncStatus::Failed);
    assert_ne!(state.status, PullRequestSyncStatus::Partial);
    assert_eq!(
        state.failure,
        Some(PullRequestSyncFailure::provider(
            PROVIDER_FAILURE_CODE,
            None,
            "provider 'github' request failed: provider endpoint unavailable",
        ))
    );
    assert_eq!(state.revision, 1);
}

#[tokio::test]
async fn a_next_cursor_without_a_checkpoint_is_refused_as_typed_error() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let account_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);
    let source = InvalidNextCursorPageSource::new(account_scope, repo_id);

    let result = sync_pull_requests(&store, &scope, &source, &clock).await;
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(
        matches!(err, Error::Validation { reason } if reason == "pull request sync next cursor is missing a checkpoint")
    );

    let state = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(state.status, PullRequestSyncStatus::Failed);
    assert_eq!(state.failure, Some(PullRequestSyncFailure::InvalidPage));
}

struct GitlabRateLimitedPageSource {
    adapter: GitlabAdapter,
    repo: RepositoryIdentity,
}

impl GitlabRateLimitedPageSource {
    fn new(adapter: GitlabAdapter, repo: RepositoryIdentity) -> Self {
        Self { adapter, repo }
    }
}

impl PullRequestPageSource for GitlabRateLimitedPageSource {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor> {
        match checkpoint {
            Some(cursor) => {
                PullRequestSyncCursor::next(self.adapter.scope(), self.repo.remote_id(), cursor)
            }
            None => Ok(PullRequestSyncCursor::first(self.adapter.scope(), self.repo.remote_id())),
        }
    }

    fn fetch_page(
        &self,
        cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage>> + Send + '_>> {
        Box::pin(async move {
            let outcome = self.adapter.sync_pull_requests(&self.repo, cursor).await?;
            outcome.into_available().map_err(|_| Error::Validation {
                reason: "pull request sync capability unavailable".to_owned(),
            })
        })
    }
}

#[tokio::test]
async fn a_rate_limited_refusal_records_the_rate_limited_failure() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let api_origin = InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap();
    let web_origin = InstanceOrigin::parse("https://gitlab.com").unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitLab, Deployment::Cloud, api_origin, web_origin);
    let account = AccountId::new("12345").unwrap();
    let account_scope = AccountScope::new(instance, account);
    let repo = RepositoryIdentity::new(
        account_scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    );
    let token = ApiToken::new(FIXTURE_TOKEN).unwrap();
    let credential = BoundCredential::new(
        account_scope.clone(),
        account_scope.instance().origin().clone(),
        AuthScheme::Bearer,
        token,
    )
    .unwrap();

    let mut rate_headers = HeaderMap::new();
    rate_headers.insert(
        reqwest::header::HeaderName::from_static("retry-after"),
        reqwest::header::HeaderValue::from(RATE_LIMIT_RETRY_AFTER_SECONDS.unsigned_abs()),
    );
    let replies = vec![
        Ok(HttpResponse {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers: rate_headers.clone(),
            body: serde_json::to_vec(&serde_json::json!({"message": "rate limited"})).unwrap(),
        }),
        Ok(HttpResponse {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers: rate_headers.clone(),
            body: serde_json::to_vec(&serde_json::json!({"message": "rate limited"})).unwrap(),
        }),
        Ok(HttpResponse {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers: rate_headers,
            body: serde_json::to_vec(&serde_json::json!({"message": "rate limited"})).unwrap(),
        }),
    ];
    let transport = FixtureTransport::new(replies);
    let fixture_clock = FixtureClock::new(BASE_TIMESTAMP);
    let sleeper = AdvancingFixtureSleeper::new(fixture_clock.clone());
    let client = ApiClient::new(credential, transport).unwrap().with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        fixture_clock,
        sleeper,
        Arc::new(FixtureJitter),
    );
    let adapter = GitlabAdapter::new(client).unwrap();
    let source = GitlabRateLimitedPageSource::new(adapter, repo);

    let sync_result = sync_pull_requests(&store, &scope, &source, &clock).await;
    assert!(sync_result.is_err());

    let state = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(state.status, PullRequestSyncStatus::Failed);
    assert_eq!(
        state.failure,
        Some(PullRequestSyncFailure::RateLimited {
            reset_at: Some(
                BASE_TIMESTAMP + RATE_LIMIT_RETRY_AFTER_SECONDS * RATE_LIMITED_REPLY_COUNT
            ),
        })
    );
}

#[tokio::test]
async fn a_page_walk_is_bounded_by_the_maximum_page_count() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let source = EndlessPageSource::new(provider_scope, repo_id);
    let sync_result = sync_pull_requests(&store, &scope, &source, &clock).await;
    assert!(sync_result.is_err());

    let state = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(state.status, PullRequestSyncStatus::Failed);
    assert_eq!(state.failure, Some(PullRequestSyncFailure::PageCap));
    assert_eq!(state.revision, MAX_SYNC_PAGE_COUNT as i64);
}

#[test]
fn provider_states_map_exhaustively_onto_store_states() {
    let variants = [
        (PullRequestSyncState::Open, PullRequestState::Open),
        (PullRequestSyncState::Merged, PullRequestState::Merged),
        (PullRequestSyncState::Closed, PullRequestState::Closed),
        (PullRequestSyncState::Locked, PullRequestState::Locked),
    ];
    let population = variants.len();
    let source = include_str!("../../crates/providers/src/contract/sync.rs");
    let parsed = syn::parse_file(source).expect("valid providers contract sync source");
    let parsed_count = parsed
        .items
        .into_iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "PullRequestSyncState" => {
                Some(item.variants.len())
            }
            _ => None,
        })
        .expect("PullRequestSyncState enum exists");
    assert_eq!(population, parsed_count);
    for (provider_state, expected_store_state) in variants {
        assert_eq!(map_pull_request_state(provider_state), expected_store_state);
    }
}

fn provider_enum_variant_count(name: &str) -> usize {
    let source = include_str!("../../crates/providers/src/contract/sync.rs");
    let parsed = syn::parse_file(source).expect("valid providers contract sync source");
    parsed
        .items
        .into_iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == name => Some(item.variants.len()),
            _ => None,
        })
        .expect("the named provider enum exists")
}

#[test]
fn provider_reviewer_kinds_map_exhaustively_onto_store_kinds() {
    let variants = [
        (PullRequestReviewerKind::User, StoreReviewerKind::User),
        (PullRequestReviewerKind::Team, StoreReviewerKind::Team),
    ];
    let population = variants.len();
    assert_eq!(population, provider_enum_variant_count("PullRequestReviewerKind"));
    for (provider_kind, expected) in variants {
        assert_eq!(map_reviewer_kind(provider_kind), expected);
    }
}

#[test]
fn provider_reviewer_states_map_exhaustively_onto_store_states() {
    let variants = [
        (PullRequestReviewerState::Requested, StoreReviewerState::Requested),
        (PullRequestReviewerState::Pending, StoreReviewerState::Pending),
        (PullRequestReviewerState::Commented, StoreReviewerState::Commented),
        (PullRequestReviewerState::Approved, StoreReviewerState::Approved),
        (PullRequestReviewerState::ChangesRequested, StoreReviewerState::ChangesRequested),
        (PullRequestReviewerState::Dismissed, StoreReviewerState::Dismissed),
    ];
    let population = variants.len();
    assert_eq!(population, provider_enum_variant_count("PullRequestReviewerState"));
    for (provider_state, expected) in variants {
        assert_eq!(map_reviewer_state(provider_state), expected);
    }
}

// see NGG-339: an absent reviewer set is the provider saying nothing, which the
// store must be able to tell apart from a reported empty set.
#[test]
fn an_observation_carries_the_reviewer_set_the_provider_reported() {
    let mut item = make_test_item(4_100, 41, "PR With Reviewers");
    item.reviewers = Some(vec![
        PullRequestReviewer::new(
            PullRequestReviewerKind::User,
            "octocat",
            PullRequestReviewerState::Requested,
        )
        .unwrap(),
        PullRequestReviewer::new(
            PullRequestReviewerKind::Team,
            "platform",
            PullRequestReviewerState::Approved,
        )
        .unwrap(),
    ]);

    let observation = map_observation(item).expect("observation mapped");
    let reviewers = observation.reviewers.expect("a reported reviewer set");
    assert_eq!(reviewers.len(), 2);
    assert_eq!(reviewers[0].login, "octocat");
    assert_eq!(reviewers[0].kind, StoreReviewerKind::User);
    assert_eq!(reviewers[0].state, StoreReviewerState::Requested);
    assert_eq!(reviewers[1].login, "platform");
    assert_eq!(reviewers[1].kind, StoreReviewerKind::Team);
    assert_eq!(reviewers[1].state, StoreReviewerState::Approved);

    let silent = map_observation(make_test_item(4_101, 42, "PR Without Reviewers"))
        .expect("observation mapped");
    assert_eq!(silent.reviewers, None);
}

#[tokio::test]
async fn a_partial_row_inside_the_stall_bound_reads_as_in_progress() {
    let (_dir, store, scope) = setup_test_store().await;
    const LAST_ATTEMPT_AT: i64 = BASE_TIMESTAMP + 500;
    const CHECKPOINT: &str = "checkpoint-inside-bound";

    store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.unwrap();
    let observation = map_observation(make_test_item(701, 1, "Stall Bound PR")).unwrap();
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation],
        next_cursor: Some(CHECKPOINT.to_string()),
        observed_at: LAST_ATTEMPT_AT,
    };
    store.ingest_pull_request_page(page).await.unwrap();

    let state = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
    assert_eq!(state.status, PullRequestSyncStatus::Partial);
    assert_eq!(state.last_attempt_at, LAST_ATTEMPT_AT);

    let at_boundary = LAST_ATTEMPT_AT + PARTIAL_SYNC_STALL_BOUND_SECONDS;
    assert!(partial_sync_in_progress(state.last_attempt_at, LAST_ATTEMPT_AT));
    assert!(partial_sync_in_progress(state.last_attempt_at, at_boundary));

    let resumed = store.begin_pull_request_refresh(scope, at_boundary).await.unwrap();
    assert_eq!(resumed.status, PullRequestSyncStatus::Partial);
    assert_eq!(resumed.next_cursor.as_deref(), Some(CHECKPOINT));
}

#[tokio::test]
async fn a_partial_row_past_the_stall_bound_reads_as_not_in_progress_but_resumes() {
    let (_dir, store, scope) = setup_test_store().await;
    const LAST_ATTEMPT_AT: i64 = BASE_TIMESTAMP + 500;
    const CHECKPOINT: &str = "checkpoint-past-bound";

    store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.unwrap();
    let observation = map_observation(make_test_item(702, 1, "Past Bound PR")).unwrap();
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation],
        next_cursor: Some(CHECKPOINT.to_string()),
        observed_at: LAST_ATTEMPT_AT,
    };
    store.ingest_pull_request_page(page).await.unwrap();

    let state = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
    assert_eq!(state.status, PullRequestSyncStatus::Partial);

    let one_past_boundary = LAST_ATTEMPT_AT + PARTIAL_SYNC_STALL_BOUND_SECONDS + 1;
    assert!(!partial_sync_in_progress(state.last_attempt_at, one_past_boundary));

    let resumed = store.begin_pull_request_refresh(scope, one_past_boundary).await.unwrap();
    assert_eq!(resumed.status, PullRequestSyncStatus::Partial);
    assert_eq!(resumed.next_cursor.as_deref(), Some(CHECKPOINT));
}

#[test]
fn partial_sync_in_progress_holds_strictly_inside_the_stall_bound() {
    const LAST_ATTEMPT_AT: i64 = BASE_TIMESTAMP + 500;
    let strictly_inside_bound = LAST_ATTEMPT_AT + (PARTIAL_SYNC_STALL_BOUND_SECONDS / 2);

    assert!(strictly_inside_bound > LAST_ATTEMPT_AT);
    assert!(strictly_inside_bound < LAST_ATTEMPT_AT + PARTIAL_SYNC_STALL_BOUND_SECONDS);
    assert!(partial_sync_in_progress(LAST_ATTEMPT_AT, strictly_inside_bound));
}

#[test]
fn partial_sync_clock_rollback_is_stalled() {
    const LAST_ATTEMPT_AT: i64 = BASE_TIMESTAMP + 500;
    let moderately_backwards_now = BASE_TIMESTAMP;
    assert!(moderately_backwards_now < LAST_ATTEMPT_AT);
    assert!(!partial_sync_in_progress(LAST_ATTEMPT_AT, moderately_backwards_now));

    let extreme_last_attempt_at = i64::MAX;
    let extreme_backwards_now = i64::MIN;
    assert!(extreme_backwards_now < extreme_last_attempt_at);
    assert!(!partial_sync_in_progress(extreme_last_attempt_at, extreme_backwards_now));
}

#[test]
fn pr_stale_reason_exhaustively_covers_refresh_stalled() {
    let source = include_str!("../../crates/shared-types/src/pull_request_ipc.rs");
    let parsed = syn::parse_file(source).expect("valid shared-types pull_request_ipc source");
    let parsed_variants: Vec<String> = parsed
        .items
        .into_iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "PrStaleReason" => {
                Some(item.variants.into_iter().map(|v| v.ident.to_string()).collect())
            }
            _ => None,
        })
        .expect("PrStaleReason enum exists");
    let population = parsed_variants.len();
    const MIN_EXPECTED_VARIANTS: usize = 2;
    assert!(population >= MIN_EXPECTED_VARIANTS);
    assert!(parsed_variants.contains(&"RefreshInProgress".to_string()));
    assert!(parsed_variants.contains(&"RefreshStalled".to_string()));
}

struct FixtureClock(AtomicI64);

impl FixtureClock {
    fn new(now: i64) -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(now)))
    }
}

impl Clock for FixtureClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

struct FixtureSleeper;

impl Sleeper for FixtureSleeper {
    fn sleep(&self, _duration: std::time::Duration) -> SleepFuture<'_> {
        Box::pin(async {})
    }
}

struct AdvancingFixtureSleeper {
    clock: Arc<FixtureClock>,
}

impl AdvancingFixtureSleeper {
    fn new(clock: Arc<FixtureClock>) -> Arc<Self> {
        Arc::new(Self { clock })
    }
}

impl Sleeper for AdvancingFixtureSleeper {
    fn sleep(&self, duration: std::time::Duration) -> SleepFuture<'_> {
        self.clock.0.fetch_add(duration.as_secs() as i64, Ordering::SeqCst);
        Box::pin(async {})
    }
}

struct FixtureJitter;

impl Jitter for FixtureJitter {
    fn millis_upto(&self, _ceiling_millis: u64) -> Result<u64> {
        Ok(0)
    }
}

struct FixtureTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl FixtureTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }
}

impl HttpTransport for FixtureTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

fn fixture_graphql_response(data: serde_json::Value) -> TransportResult {
    Ok(HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&serde_json::json!({ "data": data })).unwrap(),
    })
}

fn fixture_gitlab_response(items: serde_json::Value) -> TransportResult {
    Ok(HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&items).unwrap(),
    })
}

fn fixture_github_pr_node() -> serde_json::Value {
    serde_json::json!({
        "fullDatabaseId": "900",
        "number": 7,
        "title": "Feature MR",
        "state": "OPEN",
        "isDraft": false,
        "body": "Implements the feature.",
        "changedFiles": 3,
        "headRefOid": OID_A,
        "baseRefOid": OID_B,
        "headRefName": "feature",
        "baseRefName": "main",
        "author": { "__typename": "User", "login": "developer" },
        "assignees": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "additions": 10,
        "deletions": 2,
        "mergeable": "MERGEABLE",
        "reviewDecision": serde_json::Value::Null,
        "createdAt": "2026-09-06T12:00:00Z",
        "updatedAt": "2026-09-06T12:00:00Z",
        "reviewRequests": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "latestReviews": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "labels": {
            "nodes": [{ "name": "feature", "color": "0e8a16" }],
            "pageInfo": { "hasNextPage": false }
        }
    })
}

fn fixture_github_pr_node_merged() -> serde_json::Value {
    serde_json::json!({
        "fullDatabaseId": "901",
        "number": 8,
        "title": "Merged Feature MR",
        "state": "MERGED",
        "isDraft": false,
        "body": "Implements the feature.",
        "changedFiles": 3,
        "headRefOid": OID_A,
        "baseRefOid": OID_B,
        "headRefName": "feature",
        "baseRefName": "main",
        "author": { "__typename": "User", "login": "developer" },
        "assignees": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "additions": 10,
        "deletions": 2,
        "mergeable": "UNKNOWN",
        "reviewDecision": serde_json::Value::Null,
        "createdAt": "2026-09-06T12:00:00Z",
        "updatedAt": "2026-09-06T12:00:00Z",
        "reviewRequests": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "latestReviews": { "nodes": [], "pageInfo": { "hasNextPage": false } },
        "labels": {
            "nodes": [{ "name": "feature", "color": "0e8a16" }],
            "pageInfo": { "hasNextPage": false }
        }
    })
}

fn fixture_github_page(nodes: Vec<serde_json::Value>) -> serde_json::Value {
    serde_json::json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": nodes,
                "pageInfo": { "hasNextPage": false, "endCursor": serde_json::Value::Null }
            }
        }
    })
}

fn fixture_gitlab_mr_node() -> serde_json::Value {
    serde_json::json!({
        "id": 900,
        "iid": 7,
        "title": "Feature MR",
        "state": "opened",
        "target_project_id": 42,
        "source_project_id": 42,
        "sha": OID_A,
        "diff_refs": {
            "head_sha": OID_A,
            "base_sha": OID_B,
            "start_sha": OID_B,
        },
        "author": { "username": "developer" },
        "labels": ["feature"],
        "reviewers": [],
        "created_at": "2026-09-06T12:00:00Z",
        "updated_at": "2026-09-06T12:00:00Z",
    })
}

fn fixture_gitlab_mr_node_merged() -> serde_json::Value {
    serde_json::json!({
        "id": 901,
        "iid": 8,
        "title": "Merged Feature MR",
        "state": "merged",
        "target_project_id": 42,
        "source_project_id": 42,
        "sha": OID_A,
        "diff_refs": {
            "head_sha": OID_A,
            "base_sha": OID_B,
            "start_sha": OID_B,
        },
        "author": { "username": "developer" },
        "labels": ["feature"],
        "reviewers": [],
        "created_at": "2026-09-06T12:00:00Z",
        "updated_at": "2026-09-06T12:00:00Z",
    })
}

fn fixture_github_adapter(transport: Arc<FixtureTransport>) -> (GithubAdapter, RepositoryIdentity) {
    let scope = test_account_scope();
    let repo = RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("octocat/hello-world").unwrap(),
    );
    let token = ApiToken::new(FIXTURE_TOKEN).unwrap();
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        token,
    )
    .unwrap();
    let client = ApiClient::new(credential, transport).unwrap().with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        FixtureClock::new(BASE_TIMESTAMP),
        Arc::new(FixtureSleeper),
        Arc::new(FixtureJitter),
    );
    (GithubAdapter::new(client).unwrap(), repo)
}

fn fixture_gitlab_adapter(transport: Arc<FixtureTransport>) -> (GitlabAdapter, RepositoryIdentity) {
    let api_origin = InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap();
    let web_origin = InstanceOrigin::parse("https://gitlab.com").unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitLab, Deployment::Cloud, api_origin, web_origin);
    let account = AccountId::new("12345").unwrap();
    let scope = AccountScope::new(instance, account);
    let repo = RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    );
    let token = ApiToken::new(FIXTURE_TOKEN).unwrap();
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        token,
    )
    .unwrap();
    let client = ApiClient::new(credential, transport).unwrap().with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        FixtureClock::new(BASE_TIMESTAMP),
        Arc::new(FixtureSleeper),
        Arc::new(FixtureJitter),
    );
    (GitlabAdapter::new(client).unwrap(), repo)
}

#[tokio::test]
async fn a_gitlab_page_and_a_github_page_produce_the_same_store_observations() {
    let github_transport =
        FixtureTransport::new(vec![fixture_graphql_response(fixture_github_page(vec![
            fixture_github_pr_node(),
            fixture_github_pr_node_merged(),
        ]))]);
    let (github_adapter, github_repo) = fixture_github_adapter(github_transport.clone());
    let github_cursor =
        PullRequestSyncCursor::first(github_adapter.scope(), github_repo.remote_id());
    let github_outcome =
        github_adapter.sync_pull_requests(&github_repo, github_cursor).await.unwrap();
    let github_page = github_outcome.into_available().unwrap();
    let github_population = github_page.items.len();
    assert_eq!(github_population, 2);
    let mut github_items = github_page.items.into_iter();
    let github_item_0 = github_items.next().unwrap();
    let github_item_1 = github_items.next().unwrap();

    let gitlab_transport =
        FixtureTransport::new(vec![fixture_gitlab_response(serde_json::json!([
            fixture_gitlab_mr_node(),
            fixture_gitlab_mr_node_merged(),
        ]))]);
    let (gitlab_adapter, gitlab_repo) = fixture_gitlab_adapter(gitlab_transport.clone());
    let gitlab_cursor =
        PullRequestSyncCursor::first(gitlab_adapter.scope(), gitlab_repo.remote_id());
    let gitlab_outcome =
        gitlab_adapter.sync_pull_requests(&gitlab_repo, gitlab_cursor).await.unwrap();
    let gitlab_page = gitlab_outcome.into_available().unwrap();
    let gitlab_population = gitlab_page.items.len();
    assert_eq!(gitlab_population, 2);
    let mut gitlab_items = gitlab_page.items.into_iter();
    let gitlab_item_0 = gitlab_items.next().unwrap();
    let gitlab_item_1 = gitlab_items.next().unwrap();

    let github_requests = github_transport.requests.lock().unwrap();
    let github_req_population = github_requests.len();
    assert_eq!(github_req_population, 1);
    let gql_req = &github_requests[0];
    let gql_body: serde_json::Value =
        serde_json::from_slice(gql_req.body().unwrap().as_bytes().unwrap()).unwrap();
    let query_str = gql_body["query"].as_str().unwrap();
    assert!(query_str.contains("$states"));

    let gitlab_requests = gitlab_transport.requests.lock().unwrap();
    let gitlab_req_population = gitlab_requests.len();
    assert_eq!(gitlab_req_population, 1);
    let gitlab_req = &gitlab_requests[0];
    assert!(gitlab_req.url().query_pairs().any(|(k, v)| k == "state" && v == "all"));

    let github_obs_0 = map_observation(github_item_0).unwrap();
    let mut gitlab_obs_0 = map_observation(gitlab_item_0).unwrap();
    assert_eq!(
        gitlab_obs_0.facts.conflict_target_oid.as_ref().map(|oid| oid.as_str()),
        Some(OID_B)
    );
    gitlab_obs_0.facts.conflict_target_oid = None;
    assert_eq!(github_obs_0, gitlab_obs_0);
    assert_eq!(github_obs_0.state, PullRequestState::Open);

    let github_obs_1 = map_observation(github_item_1).unwrap();
    let mut gitlab_obs_1 = map_observation(gitlab_item_1).unwrap();
    assert_eq!(
        gitlab_obs_1.facts.conflict_target_oid.as_ref().map(|oid| oid.as_str()),
        Some(OID_B)
    );
    gitlab_obs_1.facts.conflict_target_oid = None;
    assert_eq!(github_obs_1, gitlab_obs_1);
    assert_eq!(github_obs_1.state, PullRequestState::Merged);
}

struct CursorRecordingPageSource<S> {
    inner: S,
    recorded_cursor: Arc<Mutex<Option<PullRequestSyncCursor>>>,
}

impl<S> CursorRecordingPageSource<S> {
    fn new(inner: S) -> (Self, Arc<Mutex<Option<PullRequestSyncCursor>>>) {
        let recorded_cursor = Arc::new(Mutex::new(None));
        (Self { inner, recorded_cursor: Arc::clone(&recorded_cursor) }, recorded_cursor)
    }
}

impl<S: PullRequestPageSource> PullRequestPageSource for CursorRecordingPageSource<S> {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor> {
        self.inner.cursor(checkpoint)
    }

    fn fetch_page(
        &self,
        cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage>> + Send + '_>> {
        {
            let mut guard = self.recorded_cursor.lock().unwrap();
            if guard.is_none() {
                *guard = Some(cursor.clone());
            }
        }
        self.inner.fetch_page(cursor)
    }
}

#[tokio::test]
async fn a_refresh_after_a_page_cap_resumes_from_the_stored_cursor() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let first_source = EndlessPageSource::new(provider_scope.clone(), repo_id.clone());
    let first_result = sync_pull_requests(&store, &scope, &first_source, &clock).await;
    assert!(first_result.is_err());

    let state_after_cap = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
    assert_eq!(state_after_cap.status, PullRequestSyncStatus::Failed);
    assert_eq!(state_after_cap.failure, Some(PullRequestSyncFailure::PageCap));
    let stored_checkpoint = state_after_cap.next_cursor.expect("checkpoint exists");

    let inspecting = InspectingPageSource::new(
        provider_scope.clone(),
        repo_id.clone(),
        Arc::clone(&store),
        scope.clone(),
    );
    let (second_source, recorded_cursor) = CursorRecordingPageSource::new(inspecting);

    let second_result = sync_pull_requests(&store, &scope, &second_source, &clock).await;
    assert!(second_result.is_ok());

    let received = recorded_cursor.lock().unwrap().clone().expect("received cursor");
    assert_eq!(received.checkpoint(), Some(stored_checkpoint.as_str()));
}

#[tokio::test]
async fn a_refresh_after_a_completed_walk_starts_from_the_first_page() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let first_source = InspectingPageSource::new(
        provider_scope.clone(),
        repo_id.clone(),
        Arc::clone(&store),
        scope.clone(),
    );
    let first_result = sync_pull_requests(&store, &scope, &first_source, &clock).await;
    assert!(first_result.is_ok());

    let completed_state = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
    assert_eq!(completed_state.status, PullRequestSyncStatus::Complete);
    assert_eq!(completed_state.next_cursor, None);

    let second_inspecting = InspectingPageSource::new(
        provider_scope.clone(),
        repo_id.clone(),
        Arc::clone(&store),
        scope.clone(),
    );
    let (second_source, recorded_cursor) = CursorRecordingPageSource::new(second_inspecting);

    let second_result = sync_pull_requests(&store, &scope, &second_source, &clock).await;
    assert!(second_result.is_ok());

    let received = recorded_cursor.lock().unwrap().clone().expect("received cursor");
    assert_eq!(received.checkpoint(), None);
    match &received {
        PullRequestSyncCursor::First { .. } => {}
        PullRequestSyncCursor::Next(_) => {
            panic!("expected first-page cursor after completed walk, got checkpoint cursor");
        }
    }
}

#[tokio::test]
async fn a_resumed_refresh_completes_the_walk_and_records_completion() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let provider_scope = test_account_scope();
    let repo_id = RemoteRepositoryId::from_number(42);

    let cap_source = EndlessPageSource::new(provider_scope.clone(), repo_id.clone());
    let cap_result = sync_pull_requests(&store, &scope, &cap_source, &clock).await;
    assert!(cap_result.is_err());

    let state_after_cap = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
    assert_eq!(state_after_cap.status, PullRequestSyncStatus::Failed);
    assert_eq!(state_after_cap.failure, Some(PullRequestSyncFailure::PageCap));

    let final_item = make_test_item(999, 999, "Terminal PR");
    let final_page = PullRequestSyncPage {
        items: vec![final_item],
        next: None,
        skipped: Vec::new(),
        rate_limit: RateLimit::default(),
    };
    let resume_source =
        ScriptedPageSource::new(provider_scope.clone(), repo_id.clone(), vec![Ok(final_page)]);

    let resume_result = sync_pull_requests(&store, &scope, &resume_source, &clock).await;
    assert!(resume_result.is_ok());

    let final_state = resume_result.unwrap();
    assert_eq!(final_state.status, PullRequestSyncStatus::Complete);
    assert!(final_state.last_complete_at.is_some());
    assert_eq!(final_state.generation, 2);
    assert_eq!(final_state.revision, 1);
    assert_eq!(final_state.next_cursor, None);
    assert_eq!(final_state.failure, None);

    let snapshot = store.read_pull_request_cache(scope.clone(), None).await.unwrap();
    let expected_population = MAX_SYNC_PAGE_COUNT + 1;
    assert_eq!(snapshot.items.len(), expected_population);
}

#[tokio::test]
async fn a_rate_limited_refusal_still_leaves_the_refresh_resumable() {
    let (_dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);

    let api_origin = InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap();
    let web_origin = InstanceOrigin::parse("https://gitlab.com").unwrap();
    let instance =
        ProviderInstance::new(ProviderKind::GitLab, Deployment::Cloud, api_origin, web_origin);
    let account = AccountId::new("12345").unwrap();
    let account_scope = AccountScope::new(instance, account);
    let repo = RepositoryIdentity::new(
        account_scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    );
    let token = ApiToken::new(FIXTURE_TOKEN).unwrap();
    let credential = BoundCredential::new(
        account_scope.clone(),
        account_scope.instance().origin().clone(),
        AuthScheme::Bearer,
        token,
    )
    .unwrap();

    let mut rate_headers = HeaderMap::new();
    rate_headers.insert(
        reqwest::header::HeaderName::from_static("retry-after"),
        reqwest::header::HeaderValue::from(RATE_LIMIT_RETRY_AFTER_SECONDS.unsigned_abs()),
    );
    let mut ok_headers = HeaderMap::new();
    ok_headers.insert(
        reqwest::header::HeaderName::from_static("link"),
        reqwest::header::HeaderValue::from_static(
            "<https://gitlab.com/api/v4/projects/42/merge_requests?page=2&per_page=100&state=all&order_by=created_at&sort=asc&with_merge_status_recheck=true&with_labels_details=true>; rel=\"next\"",
        ),
    );
    let replies = vec![
        Ok(HttpResponse {
            status: StatusCode::OK,
            headers: ok_headers,
            body: serde_json::to_vec(&serde_json::json!([fixture_gitlab_mr_node()])).unwrap(),
        }),
        Ok(HttpResponse {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers: rate_headers.clone(),
            body: serde_json::to_vec(&serde_json::json!({"message": "rate limited"})).unwrap(),
        }),
        Ok(HttpResponse {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers: rate_headers.clone(),
            body: serde_json::to_vec(&serde_json::json!({"message": "rate limited"})).unwrap(),
        }),
        Ok(HttpResponse {
            status: StatusCode::TOO_MANY_REQUESTS,
            headers: rate_headers,
            body: serde_json::to_vec(&serde_json::json!({"message": "rate limited"})).unwrap(),
        }),
    ];
    let transport = FixtureTransport::new(replies);
    let fixture_clock = FixtureClock::new(BASE_TIMESTAMP);
    let sleeper = AdvancingFixtureSleeper::new(fixture_clock.clone());
    let client = ApiClient::new(credential, transport).unwrap().with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        fixture_clock,
        sleeper,
        Arc::new(FixtureJitter),
    );
    let adapter = GitlabAdapter::new(client).unwrap();
    let source = GitlabRateLimitedPageSource::new(adapter, repo);

    let sync_result = sync_pull_requests(&store, &scope, &source, &clock).await;
    assert!(sync_result.is_err());

    let state = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
    assert_eq!(state.status, PullRequestSyncStatus::Failed);
    assert_eq!(
        state.failure,
        Some(PullRequestSyncFailure::RateLimited {
            reset_at: Some(
                BASE_TIMESTAMP + RATE_LIMIT_RETRY_AFTER_SECONDS * RATE_LIMITED_REPLY_COUNT
            ),
        })
    );
    let expected_checkpoint = "https://gitlab.com/api/v4/projects/42/merge_requests?page=2&per_page=100&state=all&order_by=created_at&sort=asc&with_merge_status_recheck=true&with_labels_details=true";
    assert_eq!(state.next_cursor.as_deref(), Some(expected_checkpoint));

    let resumed_state =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + 120).await.unwrap();
    assert_eq!(resumed_state.generation, 2);
    assert_eq!(resumed_state.revision, 0);
    assert_eq!(resumed_state.status, PullRequestSyncStatus::Partial);
    assert_eq!(resumed_state.failure, None);
    assert_eq!(resumed_state.next_cursor.as_deref(), Some(expected_checkpoint));

    let inspecting = InspectingPageSource::new(
        account_scope,
        RemoteRepositoryId::from_number(42),
        Arc::clone(&store),
        scope.clone(),
    );
    let (resuming_source, recorded_cursor) = CursorRecordingPageSource::new(inspecting);
    let resumed_sync_result = sync_pull_requests(&store, &scope, &resuming_source, &clock).await;
    assert!(resumed_sync_result.is_ok());

    let recorded = recorded_cursor.lock().unwrap().clone().expect("recorded cursor");
    assert_eq!(recorded.checkpoint(), Some(expected_checkpoint));
}

struct NoViewerTeams;

impl TeamMembershipSource for NoViewerTeams {
    fn viewer_teams(
        &self,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<ViewerTeamsOutcome>> + Send + '_>> {
        Box::pin(async move { Ok(ViewerTeamsOutcome::Available(ViewerTeams::none())) })
    }
}

struct StoredCursorRejectingPageSource {
    scope: AccountScope,
    repo_id: RemoteRepositoryId,
    rejects_first_page: bool,
    requested_checkpoints: Mutex<Vec<Option<String>>>,
}

impl StoredCursorRejectingPageSource {
    fn new(scope: AccountScope, repo_id: RemoteRepositoryId, rejects_first_page: bool) -> Self {
        Self { scope, repo_id, rejects_first_page, requested_checkpoints: Mutex::new(Vec::new()) }
    }
}

impl PullRequestPageSource for StoredCursorRejectingPageSource {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor> {
        self.requested_checkpoints.lock().unwrap().push(checkpoint.map(str::to_owned));
        match checkpoint {
            Some(_) => Err(Error::Validation { reason: "stored cursor rejected".to_owned() }),
            None if self.rejects_first_page => {
                Err(Error::Validation { reason: "first page rejected".to_owned() })
            }
            None => Ok(PullRequestSyncCursor::first(&self.scope, &self.repo_id)),
        }
    }

    fn fetch_page(
        &self,
        _cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage>> + Send + '_>> {
        Box::pin(async move {
            Ok(PullRequestSyncPage {
                items: vec![make_test_item(101, 1, "Recovered")],
                next: None,
                skipped: Vec::new(),
                rate_limit: RateLimit::default(),
            })
        })
    }
}

async fn store_with_stored_cursor() -> (TempDir, Arc<SqlStore>, PullRequestSyncScope, TestClock) {
    let (dir, store, scope) = setup_test_store().await;
    let clock = TestClock::new(BASE_TIMESTAMP);
    let seeding = EndlessPageSource::new(test_account_scope(), RemoteRepositoryId::from_number(42));
    assert!(sync_pull_requests(&store, &scope, &seeding, &clock).await.is_err());
    let seeded = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
    assert!(seeded.next_cursor.is_some());
    (dir, store, scope, clock)
}

#[tokio::test]
async fn a_rejected_stored_cursor_restarts_once_from_the_first_page_and_completes() {
    let (_dir, store, scope, clock) = store_with_stored_cursor().await;
    let source = StoredCursorRejectingPageSource::new(
        test_account_scope(),
        RemoteRepositoryId::from_number(42),
        false,
    );

    let state = sync_pull_requests(&store, &scope, &source, &clock).await.unwrap();

    assert_eq!(state.status, PullRequestSyncStatus::Complete);
    assert_eq!(state.failure, None);
    let requested = source.requested_checkpoints.lock().unwrap().clone();
    assert_eq!(requested.len(), 2);
    assert!(requested[0].is_some());
    assert_eq!(requested[1], None);
}

#[tokio::test]
async fn a_second_failure_after_the_cursor_restart_is_reported_without_a_third_attempt() {
    let (_dir, store, scope, clock) = store_with_stored_cursor().await;
    let source = StoredCursorRejectingPageSource::new(
        test_account_scope(),
        RemoteRepositoryId::from_number(42),
        true,
    );

    let result = sync_pull_requests(&store, &scope, &source, &clock).await;

    assert!(matches!(result, Err(Error::Validation { .. })));
    let requested = source.requested_checkpoints.lock().unwrap().clone();
    assert_eq!(requested.len(), 2);
    assert!(requested[0].is_some());
    assert_eq!(requested[1], None);
    let state = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(state.status, PullRequestSyncStatus::Failed);
    assert_eq!(state.failure, Some(PullRequestSyncFailure::InvalidPage));
}
