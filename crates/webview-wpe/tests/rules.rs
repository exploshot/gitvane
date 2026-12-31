#![cfg(target_os = "linux")]

use std::ffi::{CString, c_char, c_void};
use std::fs;
use std::net::TcpListener;
use std::num::NonZeroU16;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::ptr;

use webview_wire::{PageEvent, PageRoute, PageUnavailable};
use webview_wpe::environment::remove_leftovers;
use webview_wpe::events::EventPacer;
use webview_wpe::frames::FramePacer;
use webview_wpe::isolation::{PageNetwork, inside_container, isolation_result, page_network};
use webview_wpe::policy::{
    DeadProxy, direct_host, is_own_page, is_shown_in_page, may_navigate, network_rules, page_route,
};

const HELPER: u32 = 100;

fn port(number: u16) -> NonZeroU16 {
    NonZeroU16::new(number).expect("a port")
}

#[test]
fn only_the_exact_origin_of_the_preview_is_its_own_page() {
    let own = [
        "http://127.0.0.1:4173",
        "http://127.0.0.1:4173/",
        "http://127.0.0.1:4173/a?b#c",
        "http://127.0.0.1:4173?b",
    ];
    let foreign = [
        "http://127.0.0.1:41730/",
        "http://127.0.0.1:417/",
        "http://127.0.0.1/",
        "http://127.0.0.1:4173@example.org/",
        "http://user@127.0.0.1:4173/",
        "http://localhost:4173/",
        "http://127.0.0.2:4173/",
        "https://127.0.0.1:4173/",
        "ws://127.0.0.1:4173/",
        "blob:http://127.0.0.1:4173/id",
        "file:///etc/passwd",
        "data:text/html,x",
        "javascript:1",
        "webkit://gpu",
        "about:blank",
        "",
    ];
    for url in own {
        assert!(is_own_page(port(4173), url) && may_navigate(port(4173), url), "{url}");
    }
    for url in foreign {
        assert!(!is_own_page(port(4173), url), "{url}");
        assert_eq!(may_navigate(port(4173), url), url == "about:blank", "{url}");
    }
}

#[test]
fn the_network_rules_block_first_and_name_only_the_own_port() {
    let rules: Vec<serde_json::Value> =
        serde_json::from_str(&network_rules(port(4173))).expect("the rules are JSON");
    let (first, exceptions) = rules.split_first().expect("there are rules");
    assert_eq!(first["trigger"]["url-filter"], ".*");
    assert_eq!(first["action"]["type"], "block");
    let mut with_host = 0;
    for exception in exceptions {
        assert_eq!(exception["action"]["type"], "ignore-previous-rules");
        let filter = exception["trigger"]["url-filter"].as_str().expect("a filter");
        assert!(filter.starts_with('^'), "{filter}");
        if filter.contains("//") {
            assert!(filter.ends_with(r"://127\.0\.0\.1:4173/"), "{filter}");
            with_host += 1;
        }
    }
    assert_eq!(with_host, 3);
}

#[test]
fn a_response_that_is_not_plainly_inline_is_not_shown() {
    for shown in [None, Some("inline"), Some(" INLINE ; filename=a.html")] {
        assert!(is_shown_in_page(shown), "{shown:?}");
    }
    for refused in ["attachment", "Attachment; filename=a", "inline, attachment", "", "x"] {
        assert!(!is_shown_in_page(Some(refused)), "{refused:?}");
    }
}

#[test]
fn one_frame_is_lent_at_a_time_and_only_changes_ask_for_the_next() {
    let mut pacer = FramePacer::new().expect("pacer");
    let first = pacer.changed().expect("change").expect("a free slot");
    assert_eq!(pacer.changed().expect("change while lent"), None);
    assert_eq!(pacer.changed().expect("change while lent"), None);
    let second = pacer.taken(first).expect("taken").expect("the change waited");
    assert_ne!(first, second);
    assert!(pacer.taken(first).is_err());
    assert_eq!(pacer.taken(second).expect("taken"), None);
    assert!(pacer.taken(second).is_err());
}

#[test]
fn a_flood_of_page_events_becomes_one_of_each_kind_per_interval() {
    let mut pacer = EventPacer::default();
    assert!(pacer.starts_interval(PageEvent::Started));
    assert_eq!(pacer.take(), [PageEvent::Started]);
    for _ in 0..1000 {
        for event in [PageEvent::Started, PageEvent::Refused, PageEvent::Failed] {
            assert!(!pacer.starts_interval(event));
        }
    }
    assert!(!pacer.starts_interval(PageEvent::Started));
    assert!(pacer.needs_next_interval());
    assert_eq!(pacer.take(), [PageEvent::Refused, PageEvent::Failed, PageEvent::Started]);
    assert!(!pacer.needs_next_interval());
    assert!(pacer.starts_interval(PageEvent::Finished));
}

#[test]
fn two_documents_in_one_interval_are_not_collapsed_into_one() {
    let mut pacer = EventPacer::default();
    let route = |path: &str| PageRoute::try_from(path.to_owned()).expect("route");
    let first = PageEvent::Document { number: 1, route: route("/a") };
    let second = PageEvent::Document { number: 2, route: route("/b") };
    assert!(pacer.starts_interval(first.clone()));
    assert!(!pacer.starts_interval(second.clone()));
    assert_eq!(pacer.take(), [first, second]);
}

#[test]
fn a_change_of_an_ended_page_is_forgotten() {
    let mut pacer = FramePacer::new().expect("pacer");
    let slot = pacer.changed().expect("change").expect("a free slot");
    pacer.changed().expect("change while lent");
    pacer.forget_change();
    assert_eq!(pacer.taken(slot).expect("taken"), None);
}

struct ProcessTable(PathBuf);

impl ProcessTable {
    fn new(name: &str) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        if root.exists() {
            fs::remove_dir_all(&root).expect("clear the table");
        }
        fs::create_dir_all(&root).expect("create the table");
        fs::write(root.join("uptime"), "1 1").expect("write a non-process");
        let table = Self(root);
        table.add(HELPER, 1, "gitvane-webview", "S", "net:[1]");
        table
    }

    fn add(&self, id: u32, parent: u32, name: &str, state: &str, network: &str) {
        let process = self.0.join(id.to_string());
        fs::create_dir_all(process.join("ns")).expect("create a process");
        fs::write(process.join("stat"), format!("{id} ({name}) {state} {parent} 0 0"))
            .expect("write a status");
        symlink(network, process.join("ns/net")).expect("link a namespace");
    }

    fn page_network(&self) -> PageNetwork {
        page_network(&self.0, HELPER).expect("readable table")
    }
}

#[test]
fn a_page_process_counts_as_isolated_only_in_its_own_network() {
    let table = ProcessTable::new("isolated");
    assert_eq!(table.page_network(), PageNetwork::NoPage);
    table.add(200, 1, "WPEWebProcess", "S", "net:[2]");
    assert_eq!(table.page_network(), PageNetwork::NoPage, "the page process of another helper");
    table.add(101, HELPER, "bwrap", "S", "net:[1]");
    table.add(102, 101, "bwrap", "S", "net:[2]");
    table.add(103, 102, "WPEWebProcess", "S", "net:[2]");
    table.add(104, HELPER, "WPENetworkProcess", "S", "net:[1]");
    assert_eq!(table.page_network(), PageNetwork::Own);
    table.add(105, HELPER, "WPEWebProcess", "Z", "net:[1]");
    assert_eq!(table.page_network(), PageNetwork::Own, "an ended process");
    table.add(106, HELPER, "WPEWebProcess", "S", "net:[1]");
    assert_eq!(table.page_network(), PageNetwork::Shared, "a later process");
}

#[test]
fn a_page_process_still_starting_or_just_ended_is_a_crash_not_a_sandbox_refusal() {
    assert!(isolation_result(PageNetwork::Own).is_ok());
    let no_page = isolation_result(PageNetwork::NoPage).expect_err("no page process");
    assert_ne!(PageUnavailable::reason_of(&no_page), Some(PageUnavailable::Sandbox));
    let shared = isolation_result(PageNetwork::Shared).expect_err("a shared network");
    assert_eq!(PageUnavailable::reason_of(&shared), Some(PageUnavailable::Sandbox));
}

#[test]
fn the_committed_route_is_read_back_from_its_own_url_not_remembered() {
    let own = port(4173);
    assert_eq!(page_route(own, "http://127.0.0.1:4173").expect("route").as_str(), "/");
    assert_eq!(page_route(own, "http://127.0.0.1:4173/a").expect("route").as_str(), "/a");
    assert_eq!(page_route(own, "http://127.0.0.1:4173/b?x=1").expect("route").as_str(), "/b?x=1");
    assert!(page_route(own, "http://127.0.0.1:4174/a").is_err());
}

#[test]
fn an_over_long_address_is_trimmed_instead_of_ending_the_page() {
    let own = port(4173);
    let long_query = "x".repeat(4096);
    let url = format!("http://127.0.0.1:4173/a?{long_query}");
    assert_eq!(page_route(own, &url).expect("trimmed route").as_str(), "/a");
    let long_path = format!("/{}", "y".repeat(4096));
    let url = format!("http://127.0.0.1:4173{long_path}");
    assert_eq!(page_route(own, &url).expect("fallback route").as_str(), "/");
}

#[test]
fn a_name_with_brackets_does_not_hide_a_page_process() {
    let table = ProcessTable::new("brackets");
    table.add(101, HELPER, "a) S 1 (b", "S", "net:[1]");
    table.add(102, 101, "WPEWebProcess", "S", "net:[1]");
    assert_eq!(table.page_network(), PageNetwork::Shared);
}

#[test]
fn an_unreadable_process_table_is_an_error() {
    let table = ProcessTable::new("unreadable");
    fs::write(table.0.join(HELPER.to_string()).join("stat"), "nothing").expect("damage");
    assert!(page_network(&table.0, HELPER).is_err());
}

#[test]
fn both_container_markers_are_found() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("containers");
    if root.exists() {
        fs::remove_dir_all(&root).expect("clear the root");
    }
    for (name, marker) in [("flatpak", ".flatpak-info"), ("podman", "run/.containerenv")] {
        let system = root.join(name);
        fs::create_dir_all(system.join("run")).expect("create the root");
        assert!(!inside_container(&system).expect("readable"));
        fs::write(system.join(marker), "").expect("write the marker");
        assert!(inside_container(&system).expect("readable"), "{marker}");
    }
}

unsafe extern "C" {
    fn g_object_unref(object: *mut c_void);
    fn g_error_free(error: *mut c_void);
    fn g_simple_proxy_resolver_new(
        default_proxy: *const c_char,
        ignored_hosts: *const *const c_char,
    ) -> *mut c_void;
    fn soup_session_new() -> *mut c_void;
    fn soup_session_set_proxy_resolver(session: *mut c_void, resolver: *mut c_void);
    fn soup_session_send(
        session: *mut c_void,
        message: *mut c_void,
        cancellable: *mut c_void,
        error: *mut *mut c_void,
    ) -> *mut c_void;
    fn soup_message_new(method: *const c_char, uri: *const c_char) -> *mut c_void;
}

fn is_answered(proxy: &DeadProxy, own: NonZeroU16, url: &str) -> bool {
    let text = |text: String| CString::new(text).expect("no zero byte");
    let (proxy, direct, url) = (text(proxy.uri()), text(direct_host(own)), text(url.to_owned()));
    let direct_hosts = [direct.as_ptr(), ptr::null()];
    let mut error = ptr::null_mut();
    unsafe {
        let resolver = g_simple_proxy_resolver_new(proxy.as_ptr(), direct_hosts.as_ptr());
        let session = soup_session_new();
        soup_session_set_proxy_resolver(session, resolver);
        let message = soup_message_new(c"GET".as_ptr(), url.as_ptr());
        assert!(!message.is_null());
        let answer = soup_session_send(session, message, ptr::null_mut(), &raw mut error);
        let answered = !answer.is_null();
        assert_eq!(answered, error.is_null());
        for object in [answer, message, session, resolver] {
            if !object.is_null() {
                g_object_unref(object);
            }
        }
        if !error.is_null() {
            g_error_free(error);
        }
        answered
    }
}

// the resolver and session calls are those of WebKit's
// SoupNetworkSession::setProxySettings.
#[test]
fn a_refusing_proxy_never_leads_to_a_direct_connection() {
    let own = TcpListener::bind("127.0.0.1:0").expect("own port");
    let other = TcpListener::bind("127.0.0.1:0").expect("other port");
    let own_port = own.local_addr().expect("own address").port();
    let other_port = other.local_addr().expect("other address").port();
    let proxy = DeadProxy::reserve().expect("dead proxy");
    let server = std::thread::spawn(move || {
        let (mut stream, _) = own.accept().expect("the own port is reached directly");
        let read = std::io::Read::read(&mut stream, &mut [0; 4096]).expect("a request");
        assert!(read > 0);
        std::io::Write::write_all(
            &mut stream,
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .expect("answer");
        own.set_nonblocking(true).expect("nonblocking");
        own
    });
    assert!(is_answered(&proxy, port(own_port), &format!("http://127.0.0.1:{own_port}/")));
    let own = server.join().expect("server");
    let refused = [
        format!("http://127.0.0.1:{other_port}/"),
        format!("https://127.0.0.1:{other_port}/"),
        format!("http://127.0.0.2:{own_port}/"),
        format!("http://localhost:{own_port}/"),
        format!("http://localhost:{other_port}/"),
        format!("http://[::1]:{other_port}/"),
    ];
    for url in refused {
        assert!(!is_answered(&proxy, port(own_port), &url), "{url}");
    }
    other.set_nonblocking(true).expect("nonblocking");
    for (name, listener) in [("own", own), ("other", other)] {
        let error = listener.accept().expect_err(name);
        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock, "{name}");
    }
}

#[test]
fn only_the_leftover_directories_of_ended_helpers_of_this_owner_are_removed() {
    let processes = ProcessTable::new("leftover-processes");
    let runtime = ProcessTable::new("leftover-runtime");
    let names = ["gitvane-webview-100", "gitvane-webview-999", "gitvane-webview-x", "other-999"];
    for name in names {
        fs::create_dir(runtime.0.join(name)).expect("create a directory");
    }
    let owner = fs::metadata(&runtime.0).expect("the owner").uid();
    let present = || names.map(|name| runtime.0.join(name).exists());
    remove_leftovers(&runtime.0, &processes.0, owner + 1).expect("readable");
    assert_eq!(present(), [true; 4]);
    remove_leftovers(&runtime.0, &processes.0, owner).expect("readable");
    assert_eq!(present(), [true, false, true, true]);
}
