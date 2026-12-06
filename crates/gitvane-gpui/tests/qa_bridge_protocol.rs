#[path = "../src/qa_bridge/protocol.rs"]
mod protocol;

use std::io::Cursor;
use std::path::PathBuf;

use protocol::{
    Action, MAX_ELEMENT_ID_BYTES, MAX_KEY_BYTES, MAX_LINE_BYTES, MAX_TEXT_CHARS, Page, ReadFailure,
    Rejection, Request, read_request_line, validate_screenshot_path,
};

fn rejection(line: &str) -> Rejection {
    Request::parse(line.as_bytes()).expect_err("request must be rejected")
}

#[test]
fn parses_each_command() {
    let parsed = [
        r#"{"command":"state"}"#,
        r#"{"command":"screenshot","path":"/tmp/a.png"}"#,
        r#"{"command":"act","action":"select_tab","index":2}"#,
        r#"{"command":"act","action":"open_page","page":"pull_requests"}"#,
        r#"{"command":"act","action":"click","element_id":"rail-dashboard"}"#,
        r#"{"command":"act","action":"type_text","text":"hello"}"#,
        r#"{"command":"act","action":"press_key","key":"cmd-k"}"#,
    ]
    .map(|line| Request::parse(line.as_bytes()).expect("valid request"));
    assert_eq!(parsed.len(), 7);
    assert_eq!(parsed[0], Request::State);
    assert_eq!(parsed[1], Request::Screenshot { path: PathBuf::from("/tmp/a.png") });
    assert_eq!(parsed[2], Request::Act { action: Action::SelectTab { index: 2 } });
    assert_eq!(parsed[3], Request::Act { action: Action::OpenPage { page: Page::PullRequests } });
}

#[test]
fn rejects_malformed_and_unknown_input() {
    let cases = [
        "",
        "not json",
        r#"{"command":"shell","line":"ls"}"#,
        r#"{"command":"state","extra":1}"#,
        r#"{"command":"act","action":"select_tab","index":-1}"#,
        r#"{"command":"act","action":"open_page","page":"nowhere"}"#,
        r#"{"command":"act","action":"select_tab"}"#,
    ];
    assert_eq!(cases.len(), 7);
    for case in cases {
        assert!(matches!(rejection(case), Rejection::MalformedRequest { .. }), "{case}");
    }
}

#[test]
fn rejects_oversized_and_control_fields() {
    let long_id = "a".repeat(MAX_ELEMENT_ID_BYTES + 1);
    let long_key = "k".repeat(MAX_KEY_BYTES + 1);
    let long_text = "t".repeat(MAX_TEXT_CHARS + 1);
    let cases = [
        (
            format!(r#"{{"command":"act","action":"click","element_id":"{long_id}"}}"#),
            Rejection::ElementIdInvalid,
        ),
        (
            r#"{"command":"act","action":"click","element_id":""}"#.to_owned(),
            Rejection::ElementIdInvalid,
        ),
        (
            r#"{"command":"act","action":"click","element_id":"a b"}"#.to_owned(),
            Rejection::ElementIdInvalid,
        ),
        (
            format!(r#"{{"command":"act","action":"press_key","key":"{long_key}"}}"#),
            Rejection::KeyInvalid,
        ),
        (
            format!(r#"{{"command":"act","action":"type_text","text":"{long_text}"}}"#),
            Rejection::TextInvalid,
        ),
        (
            r#"{"command":"act","action":"type_text","text":"a\nb"}"#.to_owned(),
            Rejection::TextInvalid,
        ),
        (r#"{"command":"act","action":"type_text","text":""}"#.to_owned(), Rejection::TextInvalid),
    ];
    assert_eq!(cases.len(), 7);
    for (line, expected) in cases {
        assert_eq!(rejection(&line), expected, "{line}");
    }
}

#[test]
fn screenshot_paths_are_validated() {
    let accepted = ["/tmp/shot.png", "/Users/dev/out/a.png"];
    let rejected = [
        ("relative.png", Rejection::PathNotAbsolute),
        ("./shot.png", Rejection::PathNotAbsolute),
        ("/tmp/../etc/shot.png", Rejection::PathTraversal),
        ("/tmp/shot.txt", Rejection::PathNotPng),
        ("/tmp/shot", Rejection::PathNotPng),
    ];
    assert_eq!(accepted.len() + rejected.len(), 7);
    for path in accepted {
        assert_eq!(validate_screenshot_path(&PathBuf::from(path)), Ok(()), "{path}");
    }
    for (path, expected) in rejected {
        assert_eq!(validate_screenshot_path(&PathBuf::from(path)), Err(expected), "{path}");
    }
    let long = format!("/{}.png", "a".repeat(protocol::MAX_PATH_BYTES));
    assert_eq!(validate_screenshot_path(&PathBuf::from(long)), Err(Rejection::PathTooLong));
}

#[test]
fn request_lines_are_bounded() {
    let mut empty = Cursor::new(Vec::new());
    assert!(matches!(read_request_line(&mut empty), Ok(None)));

    let mut framed = Cursor::new(b"{\"command\":\"state\"}\r\nrest".to_vec());
    let first = read_request_line(&mut framed).expect("read").expect("line");
    assert_eq!(first, br#"{"command":"state"}"#);

    let mut exact = Cursor::new([vec![b'a'; MAX_LINE_BYTES], vec![b'\n']].concat());
    assert_eq!(read_request_line(&mut exact).expect("read").expect("line").len(), MAX_LINE_BYTES);

    let mut oversized = Cursor::new(vec![b'a'; MAX_LINE_BYTES * 4]);
    assert!(matches!(
        read_request_line(&mut oversized),
        Err(ReadFailure::Rejected(Rejection::LineTooLong))
    ));
    assert!(oversized.position() <= (MAX_LINE_BYTES + 1) as u64);
}
