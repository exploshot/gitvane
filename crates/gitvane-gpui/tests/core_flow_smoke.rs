use std::rc::Rc;

use gitvane_core::provider_commands::{ReferenceUrls, change_request_browser_url};
use gitvane_core::repository_pull_requests::{
    LinkedPullRequests, LocalListing, RepositoryPullRequests,
};
use gitvane_gpui::atoms::{ClickHandler, SearchInput, input_field};
use gitvane_gpui::element_ids::{
    SCROLLBAR_OVERLAY_SELECTOR, SHORTCUTS_BODY_SELECTOR, SHORTCUTS_MODAL_SELECTOR,
    pull_request_row_selector, review_fixed_row_id, shortcut_row_selector,
};
use gitvane_gpui::model::{
    PullRequestRowView, RepositoryOfflineMarks, RepositoryPullRequestsBody,
    RepositoryPullRequestsModel,
};
use gitvane_gpui::organisms::{BrowserGroup, pull_request_browser};
use gitvane_gpui::shortcuts::{
    OpenShortcuts, Platform, ShortcutRegistry, capture_component_bindings, rebind_keys,
};
use gitvane_gpui::{quit, theme};
use gpui::{
    App, Context, Entity, IntoElement, Pixels, Render, ScrollDelta, ScrollEvent, ScrollHandle,
    TestAppContext, VisualTestContext, Window, div, point, prelude::*, px, size,
};
use providers::contract::identity::{
    Deployment, ProviderInstance, ProviderKind, RepositoryLocator,
};
use providers::transport::origin::InstanceOrigin;
use pull_request_support::{CI_LABEL, FULL_PATH, NOW, pull_request, repository};
use shared_types::outbox::{OutboxEnqueue, OutboxOperation};
use shared_types::provider::{
    ProviderIssueCommentRequest, ProviderReviewAction, ProviderReviewSubmit,
};
use shared_types::pull_request_ipc::{PrCacheFreshness, PrPageResponse};
use store::{
    CommitOid, CredentialReference, PULL_REQUEST_LIST_LIMIT, ProviderAccountRecord, ProviderHost,
    ProviderRepositoryRecord, PullRequestRecord, PullRequestState, RECORD_ID_LENGTH, RecordId,
    SHORT_OID_LENGTH, SqlStore, StoredDeployment, StoredProviderKind,
};
use tokio::runtime::Runtime;
use workspace_runtime::operational_settings::{InterfaceZoom, app_settings, zoom_interface};

mod idle_support;
mod pull_request_support;
mod shell_support;
mod support;

const TYPED_TEXT: &str = "abcd";
const EDIT_KEYSTROKES: &str = "backspace left left delete backspace right";
const APPENDED_TEXT: &str = "z";
const EDITED_TEXT: &str = "cz";
const INPUT_PLACEHOLDER: &str = "type here";
const EMPTY_TEXT: &str = "";

const SHORT_WINDOW_WIDTH_PX: f32 = 900.0;
const SHORT_WINDOW_HEIGHT_PX: f32 = 300.0;
const WHEEL_STEP_PX: f32 = 400.0;
const MAX_WHEEL_STEPS: usize = 400;
const LIST_PULL_REQUESTS: i32 = 300;
const LIST_PAGE_SIZE: usize = 500;

const CACHED_PULL_REQUESTS: usize = 5_000;
const COMMENT_THREAD_LENGTH: usize = 250;
const COMMENT_WORDS: usize = 80;
const ACCOUNT_ID_SEED: &str = "c3";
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

const GITHUB_API: &str = "https://api.github.com";
const GITHUB_WEB: &str = "https://github.com";
const GITHUB_REPOSITORY: &str = "owner/repository";
const GITHUB_PULL_REQUEST_URL: &str = "https://github.com/owner/repository/pull/7";
const GITLAB_API: &str = "https://git.example.com:8443/gitlab/api/v4";
const GITLAB_WEB: &str = "https://git.example.com:8443/gitlab";
const GITLAB_REPOSITORY: &str = "group/subgroup/project";
const GITLAB_MERGE_REQUEST_URL: &str =
    "https://git.example.com:8443/gitlab/group/subgroup/project/-/merge_requests/7";
const GITLAB_REPOSITORY_URL: &str = "https://git.example.com:8443/gitlab/group/subgroup/project";
const REQUEST_NUMBER: u64 = 7;

struct InputHost {
    input: SearchInput,
}

impl Render for InputHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(input_field(self.input.state()))
    }
}

struct TypingFixture {
    host: Entity<InputHost>,
    store: SqlStore,
    _data: tempfile::TempDir,
}

fn typing_fixture(cx: &mut TestAppContext) -> (TypingFixture, &mut VisualTestContext) {
    let data = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data.path()).expect("app store");
    cx.update(|cx| {
        gpui_component::init(cx);
        capture_component_bindings(cx);
        ShortcutRegistry::defaults(Platform::current()).bind(cx).expect("bind defaults");
    });
    let (host, window) = cx.add_window_view(|window, cx| InputHost {
        input: SearchInput::new(INPUT_PLACEHOLDER, window, cx, |_, _, _, _| {}),
    });
    window.update(|window, cx| host.update(cx, |host, cx| host.input.focus(window, cx)));
    support::redraw(window);
    (TypingFixture { host, store, _data: data }, window)
}

fn edited_text(fixture: &TypingFixture, window: &mut VisualTestContext) -> String {
    window.update(|window, cx| {
        fixture.host.update(cx, |host, cx| host.input.sync(EMPTY_TEXT, window, cx))
    });
    window.simulate_input(TYPED_TEXT);
    window.simulate_keystrokes(EDIT_KEYSTROKES);
    window.simulate_input(APPENDED_TEXT);
    window.update(|_, cx| fixture.host.read(cx).input.state().read(cx).value().to_string())
}

fn apply_stored_settings(store: &SqlStore, window: &mut VisualTestContext) {
    window.update(|_, cx| {
        let settings = app_settings(store).expect("stored settings");
        theme::apply(&settings.appearance, cx);
        let registry = ShortcutRegistry::with_overrides(Platform::current(), &settings.keyboard)
            .expect("registry with overrides");
        let mut bindings = registry.bindings(cx).expect("registry bindings");
        bindings.push(quit::binding(quit::quit_keystroke(), cx).expect("quit binding"));
        rebind_keys(bindings, cx);
        cx.set_global(registry);
    });
}

#[test]
fn text_field_backspace_and_delete_still_edit_after_a_settings_apply_rebinds_the_keys() {
    let mut cx = TestAppContext::single();
    let (fixture, window) = typing_fixture(&mut cx);
    assert_eq!(edited_text(&fixture, window), EDITED_TEXT);
    apply_stored_settings(&fixture.store, window);
    assert_eq!(edited_text(&fixture, window), EDITED_TEXT);
}

#[test]
fn text_field_backspace_and_delete_still_edit_after_a_zoom_apply_rebinds_the_keys() {
    let mut cx = TestAppContext::single();
    let (fixture, window) = typing_fixture(&mut cx);
    let before = app_settings(&fixture.store).expect("settings").appearance.scale_percent;
    let zoomed = zoom_interface(&fixture.store, InterfaceZoom::In).expect("zoom in");
    assert!(zoomed.appearance.scale_percent > before);
    apply_stored_settings(&fixture.store, window);
    assert_eq!(edited_text(&fixture, window), EDITED_TEXT);
}

fn is_inside(
    window: &mut VisualTestContext,
    target_selector: String,
    region: gpui::Bounds<Pixels>,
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
    let parts = shell_support::mount_shell(
        &mut cx,
        idle_support::idle_runtime(&tokio),
        Rc::new(|_| {}),
        None,
    );
    let window = parts.cx;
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
}

impl Render for ListHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let on_row = |_: &PullRequestRowView| -> ClickHandler {
            Box::new(|_: &gpui::ClickEvent, _: &mut Window, _: &mut App| {})
        };
        let rows = match self.model.body() {
            Some(RepositoryPullRequestsBody::Linked(view)) => view.rows.iter().collect(),
            _ => Vec::new(),
        };
        let groups = [BrowserGroup { caption: None, rows }];
        div().size_full().flex().flex_col().child(pull_request_browser(
            &groups,
            None,
            false,
            &RepositoryOfflineMarks::default(),
            NOW,
            &self.scroll,
            &on_row,
        ))
    }
}

fn long_pull_request_list() -> RepositoryPullRequestsModel {
    let items: Vec<_> =
        (1..=LIST_PULL_REQUESTS).map(|number| pull_request(number, false)).collect();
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
            provider_account_id: "account".to_owned(),
            needs_fact_refresh: false,
        },
        local: LocalListing::Listed(Vec::new()),
    }));
    let mut model = RepositoryPullRequestsModel::default();
    let generation = model.begin_load();
    model.apply_loaded(generation, &loaded, NOW).expect("list loads");
    model
}

#[test]
fn repository_pull_request_list_without_a_scrollbar_scrolls_to_its_last_row() {
    let model = long_pull_request_list();
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body expected");
    };
    let first = view.rows.first().expect("first row");
    assert_eq!(first.reference, format!("{FULL_PATH} #1"));
    assert!(first.pills.iter().any(|pill| pill.label == CI_LABEL));
    let last_key = view.rows.last().expect("last row").key.clone();
    let mut cx = TestAppContext::single();
    let (_host, window) =
        cx.add_window_view(|_, _| ListHost { model, scroll: ScrollHandle::new() });
    window.simulate_resize(size(px(SHORT_WINDOW_WIDTH_PX), px(SHORT_WINDOW_HEIGHT_PX)));
    support::redraw(window);
    let overlay = support::bounds(window, SCROLLBAR_OVERLAY_SELECTOR.to_owned());
    assert!(overlay.expect("scrollbar overlay").size.height > px(0.0));
    assert!(support::bounds(window, pull_request_row_selector(&last_key)).is_none());
    assert!(wheel_until_visible(
        window,
        SCROLLBAR_OVERLAY_SELECTOR,
        &pull_request_row_selector(&last_key)
    ));
}

fn seeded_id(seed: &str) -> RecordId {
    RecordId::parse(&seed.repeat(RECORD_ID_LENGTH / seed.len())).expect("seeded record id")
}

fn seeded_head() -> CommitOid {
    CommitOid::parse(&COMMIT_SEED.repeat(SHORT_OID_LENGTH / COMMIT_SEED.len())).expect("head")
}

fn cached_pull_request(head: &CommitOid, number: i32) -> PullRequestRecord {
    PullRequestRecord {
        id: RecordId::generate().expect("record id"),
        provider_repository_id: seeded_id(REPOSITORY_ID_SEED),
        remote_pull_request_id: format!("pr-{number}"),
        number,
        title: format!("Pull Request {number}"),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        fetched_at: FIXTURE_TIMESTAMP,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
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

async fn seed_large_repository(store: &SqlStore, head: &CommitOid) -> Vec<PullRequestRecord> {
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: seeded_id(ACCOUNT_ID_SEED),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: ProviderHost::parse(PROVIDER_HOST_NAME).expect("provider host"),
            origin: format!("https://{PROVIDER_HOST_NAME}:443"),
            remote_account_id: "4711".to_owned(),
            credential_reference: CredentialReference::parse(CREDENTIAL).expect("credential"),
            login: None,
        })
        .await
        .expect("account written");
    store
        .upsert_provider_repository(ProviderRepositoryRecord {
            id: seeded_id(REPOSITORY_ID_SEED),
            provider_account_id: seeded_id(ACCOUNT_ID_SEED),
            remote_repository_id: REMOTE_REPOSITORY_ID.to_owned(),
            display_name: REPOSITORY_PATH.to_owned(),
            full_path: REPOSITORY_PATH.to_owned(),
        })
        .await
        .expect("provider repository written");
    let mut records = Vec::with_capacity(CACHED_PULL_REQUESTS);
    for number in 1..=CACHED_PULL_REQUESTS {
        let record = cached_pull_request(head, i32::try_from(number).expect("number"));
        store.upsert_pull_request(record.clone()).await.expect("pull request written");
        records.push(record);
    }
    records
}

async fn queue_comment_thread_and_approval(
    store: &SqlStore,
    head: &CommitOid,
    target: &PullRequestRecord,
) {
    let number = u64::try_from(target.number).expect("number");
    for index in 0..COMMENT_THREAD_LENGTH {
        let operation = OutboxOperation::Comment(ProviderIssueCommentRequest {
            repository: outbox_repository(),
            number,
            body: format!("comment {index} {}", "word ".repeat(COMMENT_WORDS)),
        });
        store
            .enqueue_outbox(
                target.id.as_str().to_owned(),
                OutboxEnqueue {
                    idempotency_key: format!("comment-{index}"),
                    expected_head: head.as_str().to_owned(),
                    operation,
                },
                FIXTURE_TIMESTAMP,
            )
            .await
            .expect("comment queued");
    }
    let approval = OutboxOperation::Review(ProviderReviewSubmit {
        repository: outbox_repository(),
        number,
        expected_head: head.as_str().to_owned(),
        action: ProviderReviewAction::Approve,
        body: String::new(),
    });
    store
        .enqueue_outbox(
            target.id.as_str().to_owned(),
            OutboxEnqueue {
                idempotency_key: APPROVAL_KEY.to_owned(),
                expected_head: head.as_str().to_owned(),
                operation: approval,
            },
            FIXTURE_TIMESTAMP,
        )
        .await
        .expect("approval queued");
}

#[test]
fn approval_and_comment_thread_on_a_pull_request_beyond_the_cached_list_cap_resolve_on_replay() {
    let limit = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("list limit");
    assert!(CACHED_PULL_REQUESTS > limit);
    let runtime = Runtime::new().expect("tokio runtime");
    let data = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data.path()).expect("app store");
    let head = seeded_head();
    runtime.block_on(async {
        let records = seed_large_repository(&store, &head).await;
        let target = records.last().expect("pull request beyond the cap");
        queue_comment_thread_and_approval(&store, &head, target).await;
        let repository_id = seeded_id(REPOSITORY_ID_SEED);

        let identities =
            store.list_pull_request_identities(repository_id.clone()).await.expect("identities");
        assert_eq!(identities.len(), CACHED_PULL_REQUESTS);
        assert!(identities.contains(&(target.id.clone(), target.number)));

        let outbox = store.list_repository_outbox(repository_id.clone()).await.expect("outbox");
        assert_eq!(outbox.len(), COMMENT_THREAD_LENGTH + 1);
        assert!(outbox.iter().all(|(number, _)| *number == target.number));
        assert!(outbox.iter().any(|(_, entry)| entry.idempotency_key == APPROVAL_KEY));

        let by_number = store
            .find_pull_request_by_provider_repository_and_number(
                repository_id.clone(),
                target.number,
            )
            .await
            .expect("lookup by number")
            .expect("pull request beyond the cap");
        assert_eq!(by_number.id, target.id);
        let by_remote = store
            .find_pull_request_by_provider_repository_and_remote_id(
                repository_id,
                target.remote_pull_request_id.clone(),
            )
            .await
            .expect("lookup by remote id")
            .expect("pull request beyond the cap");
        assert_eq!(by_remote.id, target.id);
    });
}

fn instance(kind: ProviderKind, deployment: Deployment, api: &str, web: &str) -> ProviderInstance {
    ProviderInstance::new(
        kind,
        deployment,
        InstanceOrigin::parse(api).expect("api origin"),
        InstanceOrigin::parse(web).expect("web origin"),
    )
}

#[test]
fn open_in_provider_for_github_com_points_at_the_pull_request_page() {
    let github = instance(ProviderKind::GitHub, Deployment::Cloud, GITHUB_API, GITHUB_WEB);
    let locator = RepositoryLocator::parse(GITHUB_REPOSITORY).expect("locator");
    let url = change_request_browser_url(&github, &locator, REQUEST_NUMBER).expect("url");
    assert_eq!(url, GITHUB_PULL_REQUEST_URL);
}

#[test]
fn open_in_provider_for_self_hosted_gitlab_keeps_the_custom_port_and_base_path() {
    let gitlab = instance(ProviderKind::GitLab, Deployment::SelfHosted, GITLAB_API, GITLAB_WEB);
    let locator = RepositoryLocator::parse(GITLAB_REPOSITORY).expect("locator");
    let url = change_request_browser_url(&gitlab, &locator, REQUEST_NUMBER).expect("url");
    assert_eq!(url, GITLAB_MERGE_REQUEST_URL);
    let from_remote = ReferenceUrls::new(ProviderKind::GitLab, GITLAB_REPOSITORY_URL);
    assert_eq!(from_remote.merge_request(REQUEST_NUMBER).expect("url"), GITLAB_MERGE_REQUEST_URL);
}
