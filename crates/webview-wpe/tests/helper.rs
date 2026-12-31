#![cfg(target_os = "linux")]

mod support;

use std::collections::BTreeMap;
use std::process::Command;
use std::time::Instant;

use rustix::process::{Pid, Signal, kill_process};
use support::{Helper, PATIENCE, Site, html, size};
use webview_wire::{
    AppToHelper, FRAME_MEMORY_BYTES, HelperToApp, PROTOCOL_VERSION, PageUnavailable, encode,
};

fn site() -> Site {
    let (site, listener) = Site::listen();
    site.serve(listener, BTreeMap::from([("/", html("<body>x</body>"))]));
    site
}

#[test]
fn a_missing_private_directory_gets_a_refusal_and_no_request() {
    let site = site();
    let mut helper =
        Helper::open(site.port, "/", size(64, 64), &[("XDG_RUNTIME_DIR", "/nowhere/at/all")]);
    assert_eq!(
        helper.next(Instant::now() + PATIENCE),
        Some(HelperToApp::Unavailable { reason: PageUnavailable::Policy })
    );
    assert!(!helper.ended().success());
    assert_eq!(site.requests(), Vec::<String>::new());
}

fn bubblewrap_works() -> bool {
    Command::new(env!("GITVANE_WEBVIEW_BWRAP"))
        .args(["--ro-bind", "/", "/", "--proc", "/proc", "--dev", "/dev", "--unshare-all"])
        .args([env!("GITVANE_WEBVIEW_BWRAP"), "--version"])
        .status()
        .expect("bubblewrap starts")
        .success()
}

#[test]
fn a_page_is_shown_exactly_where_bubblewrap_works() {
    let site = site();
    let expected = bubblewrap_works();
    let mut helper = Helper::open(site.port, "/", size(64, 64), &[]);
    if !expected {
        println!("SANDBOX: bubblewrap does not work here, only the refusal is proven");
        assert_eq!(
            helper.next(Instant::now() + PATIENCE),
            Some(HelperToApp::Unavailable { reason: PageUnavailable::Sandbox })
        );
        assert!(!helper.ended().success());
        assert_eq!(site.requests(), Vec::<String>::new());
        return;
    }
    println!("SANDBOX: bubblewrap works here, a refusal is a failure");
    loop {
        match helper.next(Instant::now() + PATIENCE).expect("the page goes on") {
            HelperToApp::Unavailable { reason } => panic!("refused: {reason:?}"),
            HelperToApp::Frame { frame } => {
                assert_eq!(helper.pixel(&frame, 0, 0)[3], u8::MAX);
                assert!(site.asked_for("/"));
                return;
            }
            _ => {}
        }
    }
}

#[test]
fn a_terminated_helper_with_an_open_page_removes_its_directory() {
    if !bubblewrap_works() {
        println!("SANDBOX: bubblewrap does not work here, no page to terminate");
        return;
    }
    let site = site();
    let mut helper = Helper::open(site.port, "/", size(64, 64), &[]);
    loop {
        match helper.next(Instant::now() + PATIENCE).expect("the page goes on") {
            HelperToApp::Unavailable { reason } => panic!("refused: {reason:?}"),
            HelperToApp::Frame { .. } => break,
            _ => {}
        }
    }
    let runtime = std::env::var("XDG_RUNTIME_DIR").expect("a runtime directory");
    let private = format!("{runtime}/gitvane-webview-{}", helper.id());
    assert!(std::fs::exists(&private).expect("readable"));
    let process = i32::try_from(helper.id()).ok().and_then(Pid::from_raw).expect("a process");
    kill_process(process, Signal::TERM).expect("signal the helper");
    assert!(helper.ended().success());
    assert!(!std::fs::exists(&private).expect("readable"));
}

#[test]
fn a_broken_conversation_ends_the_helper_before_any_request() {
    let site = site();
    let hello = |version| encode(&AppToHelper::Hello { version }).expect("encode");
    let mut twice = hello(PROTOCOL_VERSION);
    twice.extend(hello(PROTOCOL_VERSION));
    let mut unknown = hello(PROTOCOL_VERSION);
    let body = format!(
        r#"{{"type":"open","port":{},"route":"/\r\nX: y","size":{{"width":9,"height":9,"scale":1000}}}}"#,
        site.port
    );
    unknown.extend(u32::try_from(body.len()).expect("length").to_be_bytes());
    unknown.extend(body.as_bytes());
    let conversations = [
        ("another version", hello(PROTOCOL_VERSION + 1)),
        ("no page", twice),
        ("a route with a line break", unknown),
        ("a huge message", vec![0xff; 8]),
    ];
    for (name, conversation) in conversations {
        let mut helper = Helper::start(FRAME_MEMORY_BYTES, &[]);
        helper.send_bytes(&conversation);
        assert!(!helper.ended().success(), "{name}");
    }
    assert_eq!(site.requests(), Vec::<String>::new());
}

#[test]
fn a_frame_memory_of_another_size_is_refused() {
    for length in [0, FRAME_MEMORY_BYTES - 1, FRAME_MEMORY_BYTES + 1] {
        assert!(!Helper::start(length, &[]).ended().success(), "{length}");
    }
}

#[test]
fn the_helper_ends_with_the_app() {
    let mut helper = Helper::start(FRAME_MEMORY_BYTES, &[]);
    helper.leave();
    helper.ended();
}
