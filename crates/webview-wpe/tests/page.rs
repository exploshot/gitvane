#![cfg(target_os = "linux")]

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::mem::discriminant;
use std::time::{Duration, Instant};

use support::{Helper, PATIENCE, Site, answer, html, size};
use webview_wire::{
    AppToHelper, FrameDescriptor, HelperToApp, PageEvent, PageNavigation, PageRoute, PageScript,
    PageScriptChannel, PageScriptMessage, PageScriptMessageLimit, PageScriptSource, PageScriptText,
    PageSize, PageUnavailable,
};

const RED: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 128, 0, 255];
const QUIET: Duration = Duration::from_secs(2);
const RED_PAGE: &str = "<style>html{background:red}</style>";

fn any_document() -> PageEvent {
    PageEvent::Document { number: 0, route: PageRoute::try_from("/".to_owned()).expect("route") }
}

impl Helper {
    fn open_with_script(
        port: u16,
        route: &str,
        page: PageSize,
        variables: &[(&str, &str)],
        script: PageScript,
    ) -> Self {
        Self::open_with(port, route, page, variables, Some(script))
    }
}

fn serve(answers: BTreeMap<&'static str, String>) -> Site {
    let (site, listener) = Site::listen();
    site.serve(listener, answers);
    site
}

fn wait_for_event(helper: &mut Helper, wanted: PageEvent) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        match helper.next(deadline).unwrap_or_else(|| panic!("no {wanted:?}")) {
            HelperToApp::Page { event } if discriminant(&event) == discriminant(&wanted) => return,
            HelperToApp::Unavailable { reason } => panic!("no page: {reason:?}"),
            HelperToApp::Frame { frame } => {
                helper.send(&AppToHelper::Taken { slot: frame.slot() });
            }
            _ => {}
        }
    }
}

fn wait_for_color(helper: &mut Helper, color: [u8; 4], (width, height): (u32, u32)) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        match helper.next(deadline).unwrap_or_else(|| panic!("no frame in {color:?}")) {
            HelperToApp::Frame { frame } => {
                let shown = shows(helper, &frame, color, (width, height));
                helper.send(&AppToHelper::Taken { slot: frame.slot() });
                if shown {
                    return;
                }
            }
            HelperToApp::Unavailable { reason } => panic!("no page: {reason:?}"),
            _ => {}
        }
    }
}

fn shows(helper: &Helper, frame: &FrameDescriptor, color: [u8; 4], size: (u32, u32)) -> bool {
    (frame.width(), frame.height()) == size
        && helper.pixel(frame, 0, 0) == color
        && helper.pixel(frame, size.0 - 1, size.1 - 1) == color
}

fn wait_for_request(site: &Site, path: &str) {
    let deadline = Instant::now() + PATIENCE;
    while !site.asked_for(path) {
        assert!(Instant::now() < deadline, "{path} is missing in {:?}", site.requests());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_page_is_drawn_follows_its_size_and_is_quiet_when_nothing_changes() {
    let site = serve(BTreeMap::from([("/", html(RED_PAGE))]));
    let mut helper = Helper::open(site.port, "/", size(320, 240), &[]);
    wait_for_color(&mut helper, RED, (320, 240));
    helper.send(&AppToHelper::Place { size: size(400, 200) });
    wait_for_color(&mut helper, RED, (400, 200));
    let twice = PageSize::checked(400, 200, 2 * webview_wire::SCALE_UNIT).expect("size");
    helper.send(&AppToHelper::Place { size: twice });
    wait_for_color(&mut helper, RED, (800, 400));
    let settled = Instant::now() + QUIET;
    while let Some(message) = helper.next(settled) {
        if let HelperToApp::Frame { frame } = message {
            helper.send(&AppToHelper::Taken { slot: frame.slot() });
        }
    }
    assert_eq!(helper.next(Instant::now() + QUIET), None);
}

#[test]
fn nothing_but_the_own_port_is_reached() {
    let other = serve(BTreeMap::new());
    let body = format!(
        r#"<style>html{{background:red}}</style>
<link rel=preconnect href="http://127.0.0.1:{other}/">
<link rel=dns-prefetch href="http://localhost:{other}/">
<link rel=stylesheet href="http://localhost:{other}/style">
<img src="http://127.0.0.1:{other}/img"><img src="/own-image">
<iframe src="http://127.0.0.1:{other}/frame"></iframe>
<script>
const tries = [
  () => fetch('http://127.0.0.1:{other}/fetch', {{mode: 'no-cors'}}),
  () => fetch('/redirect', {{mode: 'no-cors'}}),
  () => navigator.sendBeacon('http://127.0.0.1:{other}/beacon', 'x'),
  () => new WebSocket('ws://127.0.0.1:{other}/socket'),
  () => new WebSocket('ws://127.0.0.1:{own}/own-socket'),
  () => new EventSource('http://[::1]:{other}/events'),
  () => new Worker(URL.createObjectURL(new Blob(["fetch('http://127.0.0.1:{other}/worker')"]))),
];
for (const attempt of tries) {{
  try {{ Promise.resolve(attempt()).catch(() => {{}}); }} catch (error) {{}}
}}
fetch('/types/' + [typeof RTCPeerConnection, typeof WebTransport,
  typeof navigator.serviceWorker].join('/'));
setTimeout(() => fetch('/end'), 1500);
</script>"#,
        other = other.port,
        own = "OWN_PORT",
    );
    let (site, listener) = Site::listen();
    let redirect = format!(
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{}/redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        other.port
    );
    let page = html(&body.replace("OWN_PORT", &site.port.to_string()));
    site.serve(listener, BTreeMap::from([("/", page), ("/redirect", redirect)]));
    let mut helper = Helper::open(site.port, "/", size(320, 240), &[]);
    wait_for_color(&mut helper, RED, (320, 240));
    for path in
        ["/end", "/redirect", "/own-image", "/own-socket", "/types/undefined/undefined/undefined"]
    {
        wait_for_request(&site, path);
    }
    std::thread::sleep(QUIET);
    assert_eq!(other.requests(), Vec::<String>::new());
}

#[test]
fn leaving_the_preview_and_downloads_are_refused() {
    let other = serve(BTreeMap::new());
    let attempts = [
        format!("location.href = 'http://127.0.0.1:{}/away'", other.port),
        "location.href = '/attachment'".to_owned(),
        "location.href = '/archive'".to_owned(),
        "const a = document.createElement('a'); a.href = '/file'; a.download = 'x'; \
         document.body.append(a); a.click()"
            .to_owned(),
    ];
    for attempt in attempts {
        let page = format!(
            "{RED_PAGE}<body><script>addEventListener('load', () => \
             setTimeout(() => {{ {attempt} }}, 200))</script>"
        );
        let site = serve(BTreeMap::from([
            ("/", html(&page)),
            ("/file", html("x")),
            ("/archive", answer("Content-Type: application/zip\r\n", "x")),
            (
                "/attachment",
                answer("Content-Type: text/html\r\nContent-Disposition: attachment\r\n", "x"),
            ),
        ]));
        let mut helper = Helper::open(site.port, "/", size(64, 64), &[]);
        eprintln!("{attempt}");
        wait_for_event(&mut helper, any_document());
        wait_for_event(&mut helper, PageEvent::Refused);
        helper.send(&AppToHelper::Navigate { navigation: PageNavigation::Reload });
        wait_for_event(&mut helper, any_document());
    }
    assert_eq!(other.requests(), Vec::<String>::new());
}

#[test]
fn a_new_window_and_a_local_file_never_open() {
    let page = format!(
        "{RED_PAGE}<body><a href=/window target=_blank>x</a><script>
const opened = window.open('/window');
document.querySelector('a').click();
location.href = 'file:///etc/passwd';
setTimeout(() => fetch('/end/' + (opened === null)), 1000);
</script>"
    );
    let site = serve(BTreeMap::from([("/", html(&page)), ("/window", html("x"))]));
    let mut helper = Helper::open(site.port, "/", size(64, 64), &[]);
    wait_for_event(&mut helper, any_document());
    wait_for_request(&site, "/end/true");
    assert!(!site.asked_for("/window"));
}

#[test]
fn a_page_that_empties_itself_ends_with_its_own_reason() {
    let page =
        format!("{RED_PAGE}<script>setTimeout(() => location = 'about:blank', 200)</script>");
    let site = serve(BTreeMap::from([("/", html(&page))]));
    let mut helper = Helper::open(site.port, "/", size(64, 64), &[]);
    let deadline = Instant::now() + PATIENCE;
    let reason = loop {
        if let HelperToApp::Unavailable { reason } = helper.next(deadline).expect("a reason") {
            break reason;
        }
    };
    assert_eq!(reason, PageUnavailable::LeftPreview);
    assert!(!helper.ended().success());
}

#[test]
fn going_back_before_the_first_page_is_refused() {
    let site = serve(BTreeMap::from([("/", html(RED_PAGE))]));
    let mut helper = Helper::open(site.port, "/", size(64, 64), &[]);
    wait_for_color(&mut helper, RED, (64, 64));
    helper.send(&AppToHelper::Navigate { navigation: PageNavigation::Back });
    wait_for_event(&mut helper, PageEvent::Refused);
    helper.send(&AppToHelper::Navigate { navigation: PageNavigation::Reload });
    wait_for_event(&mut helper, any_document());
}

#[test]
fn a_page_cannot_flood_the_app_with_events() {
    let other = serve(BTreeMap::new());
    let page = format!(
        "{RED_PAGE}<script>addEventListener('load', () => setInterval(() => \
         {{ location.href = 'http://127.0.0.1:{}/away' }}, 1))</script>",
        other.port
    );
    let site = serve(BTreeMap::from([("/", html(&page))]));
    let mut helper = Helper::open(site.port, "/", size(64, 64), &[]);
    wait_for_event(&mut helper, PageEvent::Refused);
    let end = Instant::now() + QUIET;
    let mut events = 0;
    while let Some(message) = helper.next(end) {
        events += usize::from(matches!(message, HelperToApp::Page { .. }));
    }
    let intervals = usize::try_from(QUIET.as_millis() / 100).expect("a count") + 2;
    assert!((1..=intervals * 6).contains(&events), "{events}");
    assert_eq!(other.requests(), Vec::<String>::new());
}

#[test]
fn the_app_can_load_another_route_and_go_back() {
    let green = html("<style>html{background:green}</style>");
    let site = serve(BTreeMap::from([("/", html(RED_PAGE)), ("/green", green)]));
    let mut helper = Helper::open(site.port, "/", size(64, 64), &[]);
    wait_for_color(&mut helper, RED, (64, 64));
    let route = String::from("/green").try_into().expect("route");
    helper.send(&AppToHelper::Load { route });
    wait_for_color(&mut helper, GREEN, (64, 64));
    helper.send(&AppToHelper::Navigate { navigation: PageNavigation::Back });
    wait_for_color(&mut helper, RED, (64, 64));
}

#[test]
fn a_script_message_carries_the_document_it_posted_from() {
    let page = html("<script>window.webkit.messageHandlers.probe.postMessage('hi')</script>");
    let site = serve(BTreeMap::from([("/", page)]));
    let script = PageScript {
        source: PageScriptSource::try_from(String::new()).expect("source"),
        channel: PageScriptChannel::try_from("probe".to_owned()).expect("channel"),
        message_limit: PageScriptMessageLimit::try_from(64).expect("limit"),
    };
    let mut helper = Helper::open_with_script(site.port, "/", size(64, 64), &[], script);
    let deadline = Instant::now() + PATIENCE;
    let message = loop {
        match helper.next(deadline).expect("a script message") {
            HelperToApp::Script { message } => break message,
            HelperToApp::Unavailable { reason } => panic!("no page: {reason:?}"),
            HelperToApp::Frame { frame } => helper.send(&AppToHelper::Taken { slot: frame.slot() }),
            _ => {}
        }
    };
    let text = PageScriptText::try_from("hi".to_owned()).expect("text");
    assert_eq!(message, PageScriptMessage::Text { text, document: 1 });
}

#[test]
fn a_second_commit_within_the_same_interval_still_matches_its_own_script_message() {
    let page = html(
        "<script>window.webkit.messageHandlers.probe.postMessage(String(performance.now()));\
         setTimeout(() => { location = '/two' }, 0)</script>",
    );
    let two = html("<script>window.webkit.messageHandlers.probe.postMessage('two')</script>");
    let site = serve(BTreeMap::from([("/", page), ("/two", two)]));
    let script = PageScript {
        source: PageScriptSource::try_from(String::new()).expect("source"),
        channel: PageScriptChannel::try_from("probe".to_owned()).expect("channel"),
        message_limit: PageScriptMessageLimit::try_from(64).expect("limit"),
    };
    let mut helper = Helper::open_with_script(site.port, "/", size(64, 64), &[], script);
    let deadline = Instant::now() + PATIENCE;
    let mut documents = Vec::new();
    while documents.len() < 2 {
        match helper.next(deadline).expect("two script messages") {
            HelperToApp::Script { message: PageScriptMessage::Text { document, .. } } => {
                documents.push(document);
            }
            HelperToApp::Unavailable { reason } => panic!("no page: {reason:?}"),
            HelperToApp::Frame { frame } => helper.send(&AppToHelper::Taken { slot: frame.slot() }),
            _ => {}
        }
    }
    assert_eq!(documents, [1, 2]);
}

fn page_processes(helper: u32) -> Vec<rustix::process::Pid> {
    let mut parents = BTreeMap::new();
    for entry in fs::read_dir("/proc").expect("process list") {
        let name = entry.expect("process").file_name();
        let Some(id) = name.to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(status) = fs::read_to_string(format!("/proc/{id}/stat")) else {
            continue;
        };
        let (head, fields) = status.rsplit_once(')').expect("a status");
        let parent = fields.split_whitespace().nth(1).expect("a parent");
        let is_page = head.ends_with("(WPEWebProcess");
        parents.insert(id, (parent.parse::<u32>().expect("a parent id"), is_page));
    }
    let belongs = |mut id: u32| {
        while let Some((parent, _)) = parents.get(&id) {
            if *parent == helper {
                return true;
            }
            id = *parent;
        }
        false
    };
    let pages = parents.iter().filter(|(id, (_, is_page))| *is_page && belongs(**id));
    pages
        .map(|(id, _)| i32::try_from(*id).expect("a process id"))
        .map(|id| rustix::process::Pid::from_raw(id).expect("a process id"))
        .collect()
}

#[test]
fn an_ended_page_process_is_reported_and_a_reload_brings_the_page_back() {
    let site = serve(BTreeMap::from([("/", html(RED_PAGE))]));
    let mut helper = Helper::open(site.port, "/", size(64, 64), &[]);
    wait_for_color(&mut helper, RED, (64, 64));
    let processes = page_processes(helper.id());
    assert!(!processes.is_empty());
    for process in processes {
        rustix::process::kill_process(process, rustix::process::Signal::KILL).expect("kill");
    }
    wait_for_event(&mut helper, PageEvent::Crashed);
    helper.send(&AppToHelper::Navigate { navigation: PageNavigation::Reload });
    wait_for_color(&mut helper, RED, (64, 64));
}

#[test]
fn the_app_leaving_ends_the_helper_and_its_page() {
    let site = serve(BTreeMap::from([("/", html(RED_PAGE))]));
    let mut helper = Helper::open(site.port, "/", size(64, 64), &[]);
    wait_for_color(&mut helper, RED, (64, 64));
    let directory = std::env::var("XDG_RUNTIME_DIR").expect("a runtime directory");
    let private = format!("{directory}/gitvane-webview-{}", helper.id());
    assert!(fs::exists(&private).expect("readable"));
    helper.leave();
    assert!(helper.ended().success());
    assert!(!fs::exists(&private).expect("readable"));
}
