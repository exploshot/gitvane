use std::cell::RefCell;
use std::rc::Rc;

use gitvane_gpui::element_ids::{
    FORGE_EMPTY_SELECTOR, FORGE_FAILED_SELECTOR, FORGE_LOADING_SELECTOR, FORGE_RETRY_ID,
};
use gitvane_gpui::model::{ForgeAction, ForgeBrowser, ForgeListing};
use gitvane_gpui::organisms::{ForgeHandler, ForgeRowMode, forge_repositories};
use gpui::{Context, IntoElement, Render, ScrollHandle, TestAppContext, Window};
use shared_types::forge_repository::{ForgeRepository, ForgeRepositoryPage, ForgeVisibility};
use shared_types::provider::{ProviderAccount, ProviderDeployment, ProviderKind};

use crate::{click_support, support};

struct Host {
    browser: ForgeBrowser,
    scroll: ScrollHandle,
    actions: Rc<RefCell<Vec<ForgeAction>>>,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let actions = self.actions.clone();
        let handler: ForgeHandler = Rc::new(move |action, _| actions.borrow_mut().push(action));
        forge_repositories(
            &self.browser,
            ForgeRowMode::CloneEach { folder: "/clones" },
            &self.scroll,
            &handler,
        )
    }
}

fn connected_browser() -> ForgeBrowser {
    let mut browser = ForgeBrowser::default();
    browser.set_accounts(
        vec![ProviderAccount {
            connection_id: "github".to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "mine".to_owned(),
            api_origin: "https://api.github.com".to_owned(),
            web_origin: "https://github.com".to_owned(),
            server_version: None,
        }],
        false,
    );
    browser
}

fn repository(name: &str) -> ForgeRepository {
    ForgeRepository {
        full_path: format!("mine/{name}"),
        name: name.to_owned(),
        web_url: format!("https://github.com/mine/{name}"),
        clone_url: format!("https://github.com/mine/{name}.git"),
        visibility: ForgeVisibility::Public,
        stars: 0,
        pushed_at: None,
        is_fork: false,
        cloned_at: None,
    }
}

#[test]
fn forge_listing_shows_loading_failure_retry_and_then_empty_results() {
    let mut browser = ForgeBrowser::default();
    browser.set_accounts(Vec::new(), true);
    assert_eq!(browser.listing(), ForgeListing::Failed);
    let mut browser = connected_browser();
    let (generation, _) = browser.begin_query(false).unwrap().unwrap();
    let actions = Rc::new(RefCell::new(Vec::new()));
    let host = Host { browser, scroll: ScrollHandle::new(), actions: actions.clone() };
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    assert!(window.debug_bounds(FORGE_LOADING_SELECTOR).is_some());
    assert!(window.debug_bounds(FORGE_EMPTY_SELECTOR).is_none());
    host.update(window, |host, cx| {
        host.browser.fail(generation);
        cx.notify();
    });
    support::redraw(window);
    assert!(window.debug_bounds(FORGE_LOADING_SELECTOR).is_none());
    assert!(window.debug_bounds(FORGE_FAILED_SELECTOR).is_some());
    click_support::click(window, FORGE_RETRY_ID.to_owned());
    assert_eq!(actions.borrow().len(), 1);
    let (retry, query) = host.update(window, |host, cx| {
        let query = host.browser.begin_query(false).unwrap().unwrap();
        cx.notify();
        query
    });
    assert_eq!(query.page(), 1);
    host.update(window, |host, cx| {
        host.browser.fail(generation);
        cx.notify();
    });
    support::redraw(window);
    assert!(window.debug_bounds(FORGE_LOADING_SELECTOR).is_some());
    assert!(window.debug_bounds(FORGE_FAILED_SELECTOR).is_none());
    host.update(window, |host, cx| {
        host.browser.apply(
            retry,
            ForgeRepositoryPage {
                items: Vec::new(),
                page: 1,
                has_more: false,
                unavailable_local_repositories: Vec::new(),
            },
        );
        cx.notify();
    });
    support::redraw(window);
    assert!(window.debug_bounds(FORGE_LOADING_SELECTOR).is_none());
    assert!(window.debug_bounds(FORGE_FAILED_SELECTOR).is_none());
    assert!(window.debug_bounds(FORGE_EMPTY_SELECTOR).is_some());
}

#[test]
fn a_failed_second_page_keeps_the_loaded_rows_and_a_new_query_drops_them() {
    let mut browser = connected_browser();
    let (generation, _) = browser.begin_query(false).unwrap().unwrap();
    browser.apply(
        generation,
        ForgeRepositoryPage {
            items: vec![repository("first")],
            page: 1,
            has_more: true,
            unavailable_local_repositories: Vec::new(),
        },
    );
    browser.toggle(0);
    assert_eq!(browser.selected_count(), 1);
    let (generation, query) = browser.begin_query(true).unwrap().unwrap();
    assert_eq!(query.page(), 2);
    browser.fail(generation);
    let host =
        Host { browser, scroll: ScrollHandle::new(), actions: Rc::new(RefCell::new(Vec::new())) };
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    assert!(window.debug_bounds(FORGE_FAILED_SELECTOR).is_none());
    host.update(window, |host, cx| {
        assert_eq!(host.browser.rows().len(), 1);
        assert_eq!(host.browser.selected_count(), 1);
        let (_, query) = host.browser.begin_query(true).unwrap().unwrap();
        assert_eq!(query.page(), 2);
        cx.notify();
    });
    support::redraw(window);
    assert!(window.debug_bounds(FORGE_LOADING_SELECTOR).is_none());
    host.update(window, |host, cx| {
        let items = vec![repository("first"), repository("second")];
        host.browser.apply(
            generation,
            ForgeRepositoryPage {
                items,
                page: 2,
                has_more: false,
                unavailable_local_repositories: Vec::new(),
            },
        );
        let listed: Vec<_> = host.browser.rows().iter().map(|row| row.name.as_str()).collect();
        assert_eq!(listed, ["first", "second"]);
        host.browser.begin_query(false).unwrap().unwrap();
        assert!(host.browser.rows().is_empty());
        assert_eq!(host.browser.selected_count(), 0);
        cx.notify();
    });
    support::redraw(window);
    assert!(window.debug_bounds(FORGE_LOADING_SELECTOR).is_some());
}
