#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use crate::pull_request_support::{FULL_PATH, NOW, pull_request, repository};
use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequestFilter, DashboardPullRequests, HiddenByFilter,
};
use gitvane_core::outbox_provider::replay_repository_outbox;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::repository_pull_requests::{
    LinkedPullRequests, LocalListing, RepositoryPullRequests,
};
use gitvane_gpui::element_ids::{
    SCROLLBAR_OVERLAY_SELECTOR, SHORTCUTS_BODY_SELECTOR, SHORTCUTS_MODAL_SELECTOR,
    pull_request_row_selector, review_fixed_row_id, shortcut_row_selector,
};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageSeverity;
use gitvane_gpui::model::{
    LocalPullRequestForm, OfflineMarks, PrDensity, PullRequestCardState, PullRequestFilter,
    RepositoryPullRequestsBody, RepositoryPullRequestsModel,
};
use gitvane_gpui::organisms::{
    RepositoryPullRequestsHandler, RepositoryPullRequestsView, repository_pull_requests_panel,
};
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::shortcuts::{
    OPEN_SHORTCUTS_ID, OpenShortcuts, Platform, ShortcutRegistry, capture_component_bindings,
};
use gitvane_gpui::views::AppShell;
use gpui::{
    Context, IntoElement, KeyContext, Keystroke, Render, ScrollDelta, ScrollEvent, ScrollHandle,
    TestAppContext, VisualTestContext, Window, div, point, prelude::*, px, size,
};
use providers::transport::SpendCaller;
use shared_types::outbox::{OutboxConflictReason, OutboxEnqueue, OutboxOperation, OutboxState};
use shared_types::provider::{
    ProviderAccountListing, ProviderAccountUnavailable, ProviderAccountView, ProviderDeployment,
    ProviderKind, ProviderReviewAction, ProviderReviewSubmit,
};
use shared_types::pull_request_inbox::{
    PrInboxAccountState, PrInboxAccountStatus, PrInboxBucket, PrInboxPage, PrInboxRow,
};
use shared_types::pull_request_ipc::{PrCacheFreshness, PrPageResponse};
use shared_types::settings_schema::SettingScope;
use store::{
    CommitOid, CredentialReference, DiffSide, DraftCommentRecord, MAX_PULL_REQUEST_PAGE_SIZE,
    PULL_REQUEST_LIST_LIMIT, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord,
    PullRequestObservation, PullRequestPage, PullRequestRecord, PullRequestState,
    PullRequestSyncScope, RECORD_ID_LENGTH, RecordId, RepoRelativePath, ReviewDraftRecord,
    ReviewDraftVerdict, SHORT_OID_LENGTH, SqlStore, StoredDeployment, StoredProviderKind,
};
use tokio::runtime::Runtime;
use workspace_runtime::settings_watch::SettingsEvent;

use crate::idle_support;
use crate::shell_support;
use crate::support;

const EMPTY_TEXT: &str = "";

const BACKSPACE_KEYSTROKE: &str = "backspace";
const BACKSPACE_ACTION_SUFFIX: &str = "Backspace";
const INPUT_KEY_CONTEXT: &str = "Input";
const SHORT_WINDOW_WIDTH_PX: f32 = 900.0;
const SHORT_WINDOW_HEIGHT_PX: f32 = 300.0;
const WHEEL_STEP_PX: f32 = 400.0;
const MAX_WHEEL_STEPS: usize = 400;
const LIST_PULL_REQUESTS: i32 = 300;
const LIST_PAGE_SIZE: u32 = 500;
const FIRST_LIST_NUMBER: i32 = 1;

const LARGE_CACHED_PULL_REQUESTS: usize = 5_000;
const LONG_THREAD_COMMENTS: usize = 500;
const THREAD_COMMENT_PATH: &str = "crates/store/src/lib.rs";
const THREAD_CONTEXT_HASH: &str = "thread-context";
const THREAD_REVIEW_BODY: &str = "long review thread";
const THREAD_COMMENT_BODY: &str = "thread comment";
const ACCOUNT_ID_SEED: &str = "c3";
const LIST_PROVIDER_ACCOUNT_ID: &str = "account";
const REMOTE_ACCOUNT_ID: &str = "4711";
const REPOSITORY_ID_SEED: &str = "d4";
const COMMIT_SEED: &str = "aa";
const FIXTURE_TIMESTAMP: i64 = 1_700_000_000;
const PROVIDER_HOST_NAME: &str = "github.com";
const CREDENTIAL: &str = "keychain:github.com/ngg";
const REPOSITORY_PATH: &str = "group/repository";
const REPOSITORY_URL: &str = "https://example.test/group/repository";
const CONNECTION: &str = "connection";
const REMOTE_REPOSITORY_ID: &str = "99001";
const APPROVAL_KEY: &str = "approval";

const SIBLING_CONNECTION: &str = "sibling-connection";
const UNAVAILABLE_CONNECTION: &str = "unavailable-connection";
const SIBLING_LOGIN: &str = "octocat";
const GITHUB_API: &str = "https://api.github.com";
const GITHUB_WEB: &str = "https://github.com";
const GITHUB_REPOSITORY: &str = "owner/repository";
const GITHUB_PULL_REQUEST_URL: &str = "https://github.com/owner/repository/pull/7";
const INBOX_NUMBER: i32 = 7;
const LOCKED_DETAIL: &str = "locked";
const LOCKED_ERROR_CODE: &str = "credential_store_unavailable";
const ONLY_ROW: usize = 1;
const LOCAL_REPOSITORY_ID_SEED: &str = "e5";
const GITLAB_CONNECTION: &str = "gitlab-connection";
const GITLAB_HOST: &str = "gitlab.example.test";
const GITLAB_WEB: &str = "https://gitlab.example.test:8443/gitlab";
const GITLAB_API: &str = "https://gitlab.example.test:8443/gitlab/api/v4";
const GITLAB_REPOSITORY: &str = "group/subgroup/project";
const GITLAB_MERGE_REQUEST_URL: &str =
    "https://gitlab.example.test:8443/gitlab/group/subgroup/project/-/merge_requests/7";

fn input_backspace_is_bound(window: &mut VisualTestContext) -> bool {
    window.update(|_, cx| {
        let stack = [KeyContext::parse(INPUT_KEY_CONTEXT).expect("input context")];
        let (bindings, _) = cx.key_bindings().borrow().bindings_for_input(
            &[Keystroke::parse(BACKSPACE_KEYSTROKE).expect("keystroke")],
            &stack,
        );
        bindings.iter().any(|binding| binding.action().name().ends_with(BACKSPACE_ACTION_SUFFIX))
    })
}

fn repository_parts(
    tokio: &Runtime,
    store: Arc<SqlStore>,
    data: &Path,
) -> shell_support::RepositoryParts {
    let environment =
        ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("environment");
    let backend = ManagedBackend::new(
        tokio.handle().clone(),
        Arc::clone(&store),
        Arc::clone(environment.provider()),
        data.to_path_buf(),
    );
    let session = crate::support::open_session(tokio, Arc::clone(&store));
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), session);
    shell_support::RepositoryParts { runtime, store, backend }
}

fn assert_text_field_bindings_survive(
    trigger: impl FnOnce(&gpui::Entity<AppShell>, &mut VisualTestContext, &SqlStore),
) {
    let tokio = Runtime::new().expect("tokio runtime");
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    let parts = repository_parts(&tokio, Arc::clone(&store), data.path());
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    let shell_support::ShellParts { shell, dashboard: _dashboard, messages, cx: window } =
        shell_support::mount_shell(
            &mut cx,
            idle_support::idle_runtime(&tokio),
            Rc::new(|_| {}),
            Some(parts),
        );
    window.update(|_, cx| capture_component_bindings(cx));
    assert!(input_backspace_is_bound(window));
    let settings =
        workspace_runtime::operational_settings::update_app_settings(&store, |settings| {
            settings.keyboard.bindings.insert(OPEN_SHORTCUTS_ID.to_owned(), "Mod+KeyR".to_owned());
            Ok(())
        })
        .expect("saved keyboard binding");
    let expected = ShortcutRegistry::with_overrides(Platform::current(), &settings.keyboard)
        .expect("registry")
        .chord_label(OPEN_SHORTCUTS_ID);
    let chord = |window: &mut VisualTestContext| {
        window.update(|_, cx| cx.global::<ShortcutRegistry>().chord_label(OPEN_SHORTCUTS_ID))
    };
    assert_ne!(chord(window), expected);
    let errors = |window: &mut VisualTestContext| {
        window.update(|_, cx| {
            messages
                .read(cx)
                .entries()
                .iter()
                .filter(|entry| entry.severity == MessageSeverity::Error)
                .map(|entry| (entry.summary.clone(), entry.detail.clone()))
                .collect::<Vec<_>>()
        })
    };
    let before = errors(window);
    trigger(&shell, window, &store);
    support::redraw(window);
    assert_eq!(errors(window), before);
    assert_eq!(chord(window), expected);
    assert!(input_backspace_is_bound(window));
}

#[test]
fn applied_settings_through_the_app_shell_keep_the_text_field_key_bindings() {
    assert_text_field_bindings_survive(|shell, window, _| {
        let settings = shell
            .read_with(&*window, |shell, _| shell.settings_view().cloned())
            .expect("settings view");
        settings.update(window, |view, cx| {
            view.apply_event(SettingsEvent::Changed(SettingScope::Global), cx)
        });
    });
}

fn is_inside(
    window: &mut VisualTestContext,
    target_selector: String,
    region: gpui::Bounds<gpui::Pixels>,
) -> bool {
    support::bounds(window, target_selector)
        .is_some_and(|target| target.top() >= region.top() && target.bottom() <= region.bottom())
}

fn wheel_until_visible(
    window: &mut VisualTestContext,
    region_selector: &str,
    target_selector: &str,
) -> bool {
    let region = support::bounds(window, region_selector.to_owned()).expect("scroll region");
    for _ in 0..MAX_WHEEL_STEPS {
        if is_inside(window, target_selector.to_owned(), region) {
            return true;
        }
        window.simulate_event(ScrollEvent {
            position: region.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-WHEEL_STEP_PX))),
            ..Default::default()
        });
        support::redraw(window);
    }
    is_inside(window, target_selector.to_owned(), region)
}

#[test]
fn shortcuts_modal_taller_than_the_window_scrolls_to_its_last_row() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let shell_support::ShellParts {
        shell: _shell,
        dashboard: _dashboard,
        messages: _messages,
        cx: window,
    } = shell_support::mount_shell(
        &mut cx,
        idle_support::idle_runtime(&tokio),
        Rc::new(|_| {}),
        None,
    );
    let registry = ShortcutRegistry::defaults(Platform::current());
    let last_row = registry.review_fixed_keys(EMPTY_TEXT).last().map(|row| row.id).expect("rows");
    window.update(|_, cx| registry.bind(cx).expect("bind defaults"));
    window.simulate_resize(size(px(SHORT_WINDOW_WIDTH_PX), px(SHORT_WINDOW_HEIGHT_PX)));
    window.dispatch_action(OpenShortcuts);
    support::redraw(window);
    let modal = support::bounds(window, SHORTCUTS_MODAL_SELECTOR.to_owned()).expect("modal");
    let body = support::bounds(window, SHORTCUTS_BODY_SELECTOR.to_owned()).expect("body");
    assert!(body.size.height > modal.size.height);
    assert!(wheel_until_visible(
        window,
        SHORTCUTS_MODAL_SELECTOR,
        &shortcut_row_selector(&review_fixed_row_id(last_row)),
    ));
}

struct ListHost {
    model: RepositoryPullRequestsModel,
    scroll: ScrollHandle,
    marked: BTreeSet<u64>,
    local_form: LocalPullRequestForm,
    offline: OfflineMarks,
}

impl Render for ListHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let view = RepositoryPullRequestsView {
            body: self.model.body(),
            syncing: false,
            selected: None,
            marked: &self.marked,
            local_form: &self.local_form,
            filter: &PullRequestFilter::default(),
            shown: self.model.shown_rows(),
            density: PrDensity::Comfortable,
            scroll: &self.scroll,
            now_seconds: NOW,
            offline: &self.offline,
            branches: Vec::new(),
            collapsed_stacks: self.model.collapsed_stacks(),
        };
        let handler: RepositoryPullRequestsHandler = Rc::new(|_, _| {});
        let panel = repository_pull_requests_panel(&view, div(), &handler);
        let list =
            div().flex().flex_col().flex_1().min_w_0().min_h_0().child(panel.flex_1().min_h_0());
        div().size_full().flex().flex_col().child(div().flex().flex_1().min_h_0().child(list))
    }
}

fn long_pull_request_list() -> RepositoryPullRequestsModel {
    let items: Vec<_> = (FIRST_LIST_NUMBER..=LIST_PULL_REQUESTS)
        .map(|number| pull_request(number, false))
        .collect();
    let loaded = RepositoryPullRequests::Linked(Box::new(LinkedPullRequests {
        repository: repository(),
        stale_remote_url: None,
        page: PrPageResponse {
            returned: items.len(),
            items,
            page: 0,
            limit: LIST_PAGE_SIZE,
            truncated: false,
            freshness: PrCacheFreshness::Fresh { fetched_at: NOW },
            provider_account_id: LIST_PROVIDER_ACCOUNT_ID.to_owned(),
            needs_fact_refresh: false,
        },
        open_pull_requests: Vec::new(),
        local: LocalListing::Listed(Vec::new()),
    }));
    let mut model = RepositoryPullRequestsModel::default();
    let generation = model.begin_load();
    model.apply_loaded(generation, &loaded, NOW).expect("list loads");
    model
}

#[test]
fn repository_pull_request_list_carries_a_scrollbar_and_scrolls_to_its_last_row() {
    let model = long_pull_request_list();
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body expected");
    };
    assert_eq!(view.rows.len(), usize::try_from(LIST_PULL_REQUESTS).expect("count"));
    assert!(view.rows.first().is_some_and(|row| row.repository == FULL_PATH));
    let shown = view.visible(&PullRequestFilter::default());
    let last_key = shown.last().expect("last row").key.clone();
    let scroll = ScrollHandle::new();
    let mut cx = TestAppContext::single();
    let (_host, window) = cx.add_window_view(|_, _| ListHost {
        model,
        scroll: scroll.clone(),
        marked: BTreeSet::new(),
        local_form: LocalPullRequestForm::default(),
        offline: OfflineMarks::default(),
    });
    window.simulate_resize(size(px(SHORT_WINDOW_WIDTH_PX), px(SHORT_WINDOW_HEIGHT_PX)));
    support::redraw(window);
    let overlay = support::bounds(window, SCROLLBAR_OVERLAY_SELECTOR.to_owned());
    assert!(overlay.expect("scrollbar overlay").size.height > px(0.0));
    assert_eq!(scroll.offset().y, px(0.0));
    assert!(support::bounds(window, pull_request_row_selector(&last_key)).is_none());
    assert!(wheel_until_visible(
        window,
        SCROLLBAR_OVERLAY_SELECTOR,
        &pull_request_row_selector(&last_key)
    ));
    assert!(scroll.offset().y < px(0.0));
}

fn seeded_id(seed: &str) -> RecordId {
    RecordId::parse(&seed.repeat(RECORD_ID_LENGTH / seed.len())).expect("seeded record id")
}

fn seeded_head(seed: &str) -> CommitOid {
    CommitOid::parse(&seed.repeat(SHORT_OID_LENGTH / seed.len())).expect("head")
}

fn cached_observation(head: &CommitOid, number: i32) -> PullRequestObservation {
    PullRequestObservation {
        remote_pull_request_id: format!("pr-{number}"),
        number,
        title: format!("Pull Request {number}"),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),
        display: Default::default(),
    }
}

fn outbox_repository() -> shared_types::provider::ProviderRepository {
    shared_types::provider::ProviderRepository {
        connection_id: CONNECTION.to_owned(),
        remote_id: REMOTE_REPOSITORY_ID.to_owned(),
        full_path: REPOSITORY_PATH.to_owned(),
        web_url: REPOSITORY_URL.to_owned(),
        can_write: true,
    }
}

async fn seed_repository_with_cached_pull_requests(
    store: &Arc<SqlStore>,
    head: &CommitOid,
    count: usize,
) -> PullRequestRecord {
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: seeded_id(ACCOUNT_ID_SEED),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: ProviderHost::parse(PROVIDER_HOST_NAME).expect("provider host"),
            origin: format!("https://{PROVIDER_HOST_NAME}:443"),
            remote_account_id: REMOTE_ACCOUNT_ID.to_owned(),
            credential_reference: CredentialReference::parse(CREDENTIAL).expect("credential"),
            login: None,
        })
        .await
        .expect("account written");
    store
        .seed_provider_repository(ProviderRepositoryRecord {
            id: seeded_id(REPOSITORY_ID_SEED),
            provider_account_id: seeded_id(ACCOUNT_ID_SEED),
            remote_repository_id: REMOTE_REPOSITORY_ID.to_owned(),
            display_name: REPOSITORY_PATH.to_owned(),
            full_path: REPOSITORY_PATH.to_owned(),
        })
        .await
        .expect("provider repository written");
    let scope = PullRequestSyncScope {
        provider_account_id: seeded_id(ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(REPOSITORY_ID_SEED),
    };
    let refresh =
        store.begin_pull_request_refresh(scope.clone(), FIXTURE_TIMESTAMP).await.expect("refresh");
    let numbers: Vec<i32> =
        (1..=count).map(|number| i32::try_from(number).expect("number")).collect();
    let page_count = numbers.chunks(MAX_PULL_REQUEST_PAGE_SIZE).count();
    let mut revision = refresh.revision;
    let mut ingested = 0;
    for (index, chunk) in numbers.chunks(MAX_PULL_REQUEST_PAGE_SIZE).enumerate() {
        let outcome = store
            .ingest_pull_request_page(PullRequestPage {
                scope: scope.clone(),
                generation: refresh.generation,
                expected_revision: revision,
                items: chunk.iter().map(|number| cached_observation(head, *number)).collect(),
                next_cursor: (index + 1 < page_count).then(|| index.to_string()),
                observed_at: FIXTURE_TIMESTAMP,
            })
            .await
            .expect("page ingested");
        revision = outcome.state.revision;
        ingested += outcome.inserted;
    }
    assert_eq!(ingested, count);
    let last = *numbers.last().expect("last number");
    store
        .find_pull_request_by_provider_repository_and_number(scope.provider_repository_id, last)
        .await
        .expect("last pull request lookup")
        .expect("last pull request cached")
}

async fn save_long_review_thread(store: &SqlStore, pull_request: &PullRequestRecord) -> RecordId {
    let draft_id = RecordId::generate().expect("draft id");
    let comments: Vec<_> = (1..=LONG_THREAD_COMMENTS)
        .map(|line| DraftCommentRecord {
            id: RecordId::generate().expect("comment id"),
            review_draft_id: draft_id.clone(),
            path: RepoRelativePath::parse(THREAD_COMMENT_PATH).expect("path"),
            side: DiffSide::Modified,
            line_start: i32::try_from(line).expect("line"),
            line_end: i32::try_from(line).expect("line"),
            context_hash: THREAD_CONTEXT_HASH.to_owned(),
            body: format!("{THREAD_COMMENT_BODY} {line}"),
            anchor_head_oid: pull_request.head_oid.clone(),
            updated_at: FIXTURE_TIMESTAMP,
        })
        .collect();
    store
        .save_review_draft(
            ReviewDraftRecord {
                id: draft_id.clone(),
                pull_request_id: pull_request.id.clone(),
                local_repository_id: seeded_id(LOCAL_REPOSITORY_ID_SEED),
                worktree_id: None,
                base_oid: pull_request.head_oid.clone(),
                head_oid: pull_request.head_oid.clone(),
                state: OutboxState::Queued,
                verdict: ReviewDraftVerdict::Commented,
                body: THREAD_REVIEW_BODY.to_owned(),
                updated_at: FIXTURE_TIMESTAMP,
            },
            comments,
        )
        .await
        .expect("long review thread saved");
    draft_id
}

#[test]
fn repository_outbox_replay_with_five_thousand_cached_pull_requests_and_long_threads_keeps_the_queued_approval()
 {
    let runtime = Runtime::new().expect("tokio runtime");
    let data = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    let environment =
        ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("environment");
    let head = seeded_head(COMMIT_SEED);
    let (report, cached, thread_comments, draft_key, outbox_after) = runtime.block_on(async {
        let target =
            seed_repository_with_cached_pull_requests(&store, &head, LARGE_CACHED_PULL_REQUESTS)
                .await;
        let target = &target;
        let draft_id = save_long_review_thread(&store, target).await;
        let draft_key = draft_id.as_str().to_owned();
        let cached = store
            .list_pull_request_identities(seeded_id(REPOSITORY_ID_SEED))
            .await
            .expect("cached identities")
            .len();
        store
            .upsert_pull_request(PullRequestRecord {
                state: PullRequestState::Closed,
                ..target.clone()
            })
            .await
            .expect("target closed");
        store
            .enqueue_outbox(
                target.id.as_str().to_owned(),
                OutboxEnqueue {
                    idempotency_key: APPROVAL_KEY.to_owned(),
                    expected_head: head.as_str().to_owned(),
                    operation: OutboxOperation::Review(ProviderReviewSubmit {
                        repository: outbox_repository(),
                        number: u64::try_from(target.number).expect("number"),
                        expected_head: head.as_str().to_owned(),
                        action: ProviderReviewAction::Approve,
                        body: String::new(),
                    }),
                },
                FIXTURE_TIMESTAMP,
            )
            .await
            .expect("approval queued");
        let report = replay_repository_outbox(
            &environment,
            outbox_repository(),
            seeded_id(ACCOUNT_ID_SEED).as_str(),
        )
        .await
        .expect("replay covers the whole cached repository");
        let outbox_after =
            store.list_outbox(target.id.as_str().to_owned()).await.expect("outbox after replay");
        let thread_comments =
            store.count_draft_comments(draft_id).await.expect("thread comments after replay");
        (report, cached, thread_comments, draft_key, outbox_after)
    });
    assert_eq!(cached, LARGE_CACHED_PULL_REQUESTS);
    assert!(cached > usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("list limit"));
    assert_eq!(usize::try_from(thread_comments).expect("comment count"), LONG_THREAD_COMMENTS);
    assert!(report.sent.is_empty());
    assert!(report.uncertain.is_empty());
    assert_eq!(report.conflicts, vec![(APPROVAL_KEY.to_owned(), OutboxConflictReason::Closed)]);
    assert_eq!(
        outbox_after
            .into_iter()
            .map(|entry| (entry.idempotency_key, entry.state))
            .collect::<Vec<_>>(),
        vec![
            (draft_key, OutboxState::Queued),
            (APPROVAL_KEY.to_owned(), OutboxState::Conflict(OutboxConflictReason::Closed)),
        ]
    );
}

fn sibling_account() -> ProviderAccountView {
    ProviderAccountView {
        connection_id: SIBLING_CONNECTION.to_owned(),
        kind: ProviderKind::GitHub,
        deployment: ProviderDeployment::Cloud,
        account_id: format!("{SIBLING_CONNECTION}-account"),
        login: SIBLING_LOGIN.to_owned(),
        api_origin: GITHUB_API.to_owned(),
        web_origin: GITHUB_WEB.to_owned(),
        server_version: None,
        provider_account_id: format!("{SIBLING_CONNECTION}-record"),
        compatibility: None,
    }
}

fn gitlab_sibling_account() -> ProviderAccountView {
    ProviderAccountView {
        connection_id: GITLAB_CONNECTION.to_owned(),
        kind: ProviderKind::GitLab,
        deployment: ProviderDeployment::SelfHosted,
        api_origin: GITLAB_API.to_owned(),
        web_origin: GITLAB_WEB.to_owned(),
        ..sibling_account()
    }
}

fn locked_account() -> ProviderAccountUnavailable {
    ProviderAccountUnavailable {
        connection_id: UNAVAILABLE_CONNECTION.to_owned(),
        detail: LOCKED_DETAIL.to_owned(),
        error_code: LOCKED_ERROR_CODE.to_owned(),
        can_disconnect: true,
        credential_store_reason: None,
        provider_account_id: None,
    }
}

fn locked_inbox_row() -> PrInboxRow {
    PrInboxRow {
        pull_request: pull_request(INBOX_NUMBER, false),
        ci_status: None,
        additions: None,
        deletions: None,
        changes_count: None,
        change_size_too_large: false,
        is_draft: false,
        connection_id: UNAVAILABLE_CONNECTION.to_owned(),
        provider_account_id: format!("{UNAVAILABLE_CONNECTION}-record"),
        provider_kind: ProviderKind::GitHub,
        provider_host: PROVIDER_HOST_NAME.to_owned(),
        repository_remote_id: format!("{GITHUB_REPOSITORY}-remote"),
        repository_full_path: GITHUB_REPOSITORY.to_owned(),
    }
}

fn inbox_page(bucket: PrInboxBucket, items: Vec<PrInboxRow>) -> PrInboxPage {
    let count = items.len();
    PrInboxPage {
        bucket,
        items,
        authored_count: count,
        review_requested_count: count,
        all_count: count,
        state_counts: Default::default(),
        truncated: false,
        accounts: [UNAVAILABLE_CONNECTION, SIBLING_CONNECTION]
            .into_iter()
            .map(|connection| PrInboxAccountStatus {
                connection_id: connection.to_owned(),
                provider_account_id: Some(format!("{connection}-record")),
                bucket: None,
                state: PrInboxAccountState::Complete,
                last_complete_at: Some(FIXTURE_TIMESTAMP),
                team_membership: None,
            })
            .collect(),
    }
}

fn locked_row_web_urls(accounts: Vec<ProviderAccountView>, row: PrInboxRow) -> Vec<Option<String>> {
    let listing = ProviderAccountListing { accounts, unavailable: vec![locked_account()] };
    let source = DashboardPullRequests::build(
        inbox_page(PrInboxBucket::ReviewRequested, vec![row]),
        inbox_page(PrInboxBucket::Authored, Vec::new()),
        HiddenByFilter::NotFiltered,
        &listing,
    )
    .expect("dashboard view");
    let PullRequestCardState::Ready(card) = PullRequestCardState::from_pull_requests(
        &source,
        DashboardPullRequestFilter::All,
        &HashMap::new(),
        NOW,
    ) else {
        panic!("card must be ready when accounts exist");
    };
    let rows: Vec<_> = card.groups.iter().flat_map(|group| group.rows.iter()).collect();
    assert_eq!(rows.len(), ONLY_ROW);
    assert!(rows.iter().all(|row| row.account_unavailable));
    rows.iter().map(|row| row.web_url.clone()).collect()
}

#[test]
fn open_in_provider_for_a_pull_request_of_a_locked_account_uses_the_sibling_account_origin() {
    let urls = locked_row_web_urls(vec![sibling_account()], locked_inbox_row());
    assert_eq!(urls, vec![Some(GITHUB_PULL_REQUEST_URL.to_owned())]);
}

#[test]
fn open_in_provider_for_a_pull_request_of_a_locked_account_uses_the_self_hosted_gitlab_port_and_base_path()
 {
    let row = PrInboxRow {
        provider_kind: ProviderKind::GitLab,
        provider_host: GITLAB_HOST.to_owned(),
        repository_full_path: GITLAB_REPOSITORY.to_owned(),
        ..locked_inbox_row()
    };
    let urls = locked_row_web_urls(vec![sibling_account(), gitlab_sibling_account()], row);
    assert_eq!(urls, vec![Some(GITLAB_MERGE_REQUEST_URL.to_owned())]);
}
