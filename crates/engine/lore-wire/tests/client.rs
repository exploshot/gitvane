use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use engine_lore_wire::{
    LoreAction, LoreAddress, LoreCall, LoreEntry, LoreHelper, LoreHostQuestion, LoreOutcome,
    LoreProgress, LoreReply, LoreRequest, LoreServer, LoreToken, LoreWorkingTree, MAX_REPLY_BYTES,
    MAX_REQUEST_BYTES,
};
use shared_errors::{Error, LoreRefusal, Result};
use tempfile::TempDir;

static ONE_PROGRAM_AT_A_TIME: Mutex<()> = Mutex::new(());
const MANY_SECONDS: Duration = Duration::from_secs(30);
const SHORT: Duration = Duration::from_millis(200);

fn program(folder: &TempDir, script: &str) -> PathBuf {
    let path = folder.path().join("helper");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn run(program: &Path, private: &Path, deadline: Duration, grace: Duration) -> Result<LoreOutcome> {
    let request = LoreRequest::new(private.to_owned(), LoreCall::Create { name: "one".into() });
    let limit = MANY_SECONDS;
    LoreHelper { program, private, deadline, limit, grace }.run(&request, &|| false)
}

fn refusal(outcome: Result<LoreOutcome>) -> (LoreRefusal, String) {
    match outcome {
        Err(Error::Lore { refusal, detail }) => (refusal, detail),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn an_answer_arrives_and_the_helper_sees_only_its_own_environment() {
    let _turn = ONE_PROGRAM_AT_A_TIME.lock().unwrap();
    let folder = TempDir::new().unwrap();
    let script = "read request\n[ -z \"$CARGO\" ] && [ \"$LORE_USE_SERVICE\" = 0 ] || exit 1\n\
                  echo '{\"Done\":\"Created\"}'";
    let helper = program(&folder, script);
    let outcome = run(&helper, folder.path(), MANY_SECONDS, MANY_SECONDS);
    assert_eq!(outcome.unwrap(), LoreOutcome::Created);
}

#[test]
fn a_helper_that_says_nothing_or_is_missing_is_a_refusal_with_the_reason() {
    let _turn = ONE_PROGRAM_AT_A_TIME.lock().unwrap();
    let folder = TempDir::new().unwrap();
    let helper = program(&folder, "echo 'no luck' >&2\nexit 3");
    let (kind, detail) = refusal(run(&helper, folder.path(), MANY_SECONDS, MANY_SECONDS));
    assert_eq!(kind, LoreRefusal::Stopped);
    assert!(detail.contains("no luck"), "{detail}");
    let helper = program(&folder, "read request\nprintf '{\"Done\":'");
    let (kind, _) = refusal(run(&helper, folder.path(), MANY_SECONDS, MANY_SECONDS));
    assert_eq!(kind, LoreRefusal::Stopped);
    let missing = folder.path().join("missing");
    let (kind, _) = refusal(run(&missing, folder.path(), MANY_SECONDS, MANY_SECONDS));
    assert_eq!(kind, LoreRefusal::HelperUnavailable);
}

#[test]
fn the_deadline_closes_the_input_first_and_ends_a_deaf_helper_after_the_grace() {
    let _turn = ONE_PROGRAM_AT_A_TIME.lock().unwrap();
    let folder = TempDir::new().unwrap();
    let polite = "read request\ncat > /dev/null\n\
                  echo '{\"Refused\":{\"refusal\":\"Stopped\",\"detail\":\"asked\"}}'";
    let helper = program(&folder, polite);
    let (kind, detail) = refusal(run(&helper, folder.path(), SHORT, MANY_SECONDS));
    assert_eq!((kind, detail.as_str()), (LoreRefusal::Stopped, "asked"));
    let helper = program(&folder, "exec sleep 60");
    let (kind, detail) = refusal(run(&helper, folder.path(), SHORT, SHORT));
    assert_eq!(kind, LoreRefusal::Stopped);
    assert_ne!(detail, "asked");
}

fn status_of(path_bytes: usize) -> LoreReply {
    let entry = LoreEntry {
        path: "x".repeat(path_bytes),
        moved_from: None,
        action: LoreAction::Added,
        folder: false,
        staged: false,
        conflicted: false,
        size: 1,
    };
    let tree = LoreWorkingTree { branch: None, entries: vec![entry] };
    LoreReply::of(Ok(LoreOutcome::Status(tree)))
}

#[test]
fn request_and_reply_have_their_own_limit_and_too_much_is_an_answer() {
    let long = status_of(MAX_REQUEST_BYTES);
    let line = long.line().unwrap();
    assert!(line.len() > MAX_REQUEST_BYTES);
    assert_eq!(serde_json::from_slice::<LoreReply>(&line).unwrap(), long);
    let line = status_of(MAX_REPLY_BYTES).line().unwrap();
    let answer = serde_json::from_slice::<LoreReply>(&line).unwrap();
    assert_eq!(refusal(answer.outcome()).0, LoreRefusal::TooLarge);

    let call = LoreCall::Stage { paths: vec!["x".repeat(MAX_REQUEST_BYTES).into()] };
    let request = LoreRequest::new("/".into(), call);
    assert!(matches!(request.line(), Err(Error::Lore { refusal: LoreRefusal::TooLarge, .. })));
    let line = serde_json::to_vec(&request).unwrap();
    let read = LoreRequest::read(&mut line.as_slice());
    assert!(matches!(read, Err(Error::Lore { refusal: LoreRefusal::TooLarge, .. })));
}

const TOKEN: &str = "aGVhZA.cGxhbnRlZC1zZWNyZXQ.c2lnbg";

fn server(url: &str, token: Option<&str>) -> LoreServer {
    LoreServer {
        url: url.to_owned(),
        confirmed: vec!["lore.example.com".to_owned(), "127.0.0.1:9".to_owned()],
        token: token.map(|token| LoreToken::parse(token).unwrap()),
    }
}

fn follow(counts: &str, deadline: Duration, limit: Duration) -> (Result<LoreOutcome>, Vec<u64>) {
    let _turn = ONE_PROGRAM_AT_A_TIME.lock().unwrap();
    let folder = TempDir::new().unwrap();
    let working = r#"printf '{"Working":{"done":%s,"total":3,"steps":7}}\n' $done"#;
    let done = r#"echo '{"Done":"Created"}'"#;
    let script =
        format!("read request\nfor done in {counts}; do sleep 0.3; {working}; done\n{done}");
    let program = &program(&folder, &script);
    let request = LoreRequest::new(folder.path().to_owned(), LoreCall::Fetch);
    let told = RefCell::new(Vec::new());
    let tell = |progress: LoreProgress| told.borrow_mut().push(progress.done);
    let helper = LoreHelper { program, private: folder.path(), deadline, limit, grace: SHORT };
    let outcome = helper.follow(&request, &|| false, &tell);
    (outcome, told.into_inner())
}

#[test]
fn only_progress_that_grows_keeps_a_call_alive_and_never_past_its_limit() {
    let deadline = Duration::from_millis(800);
    let (outcome, told) = follow("1 2 3", deadline, MANY_SECONDS);
    assert_eq!(outcome.unwrap(), LoreOutcome::Created);
    assert_eq!(told, [1, 2, 3]);
    let (outcome, _) = follow("1 1 1 1 1 1 1 1 1 1", deadline, MANY_SECONDS);
    assert_eq!(refusal(outcome).0, LoreRefusal::Stopped);
    let (outcome, _) = follow("1 2 3 4 5 6 7 8 9 10", deadline, deadline);
    assert_eq!(refusal(outcome).0, LoreRefusal::Stopped);
}

#[test]
fn an_address_names_one_host_and_nothing_else() {
    let address = LoreAddress::parse(" lores://Lore.Example.com:5000/team/game/ ").unwrap();
    assert_eq!(address.url(), "lores://Lore.Example.com:5000".to_lowercase());
    assert_eq!((address.host(), address.repository()), ("lore.example.com", "team/game"));
    let refused = [
        "https://lore.example.com/game",
        "lores://user@lore.example.com/game",
        "lores://user:secret@lore.example.com/game",
        "lores://lore.example.com/game?token=1",
        "lores:///game",
        "lores://localhost/game",
        "lores://[::1]/game",
        "game",
    ];
    for text in refused {
        assert!(LoreAddress::parse(text).is_err(), "{text}");
    }
    for (text, name) in [
        ("lore://127.0.0.1:9/game", "127.0.0.1:9"),
        ("lore://localhost/game", "localhost:41337"),
        ("lores://[::1]:5000/game", "[::1]:5000"),
        ("lores://localhost:443/game", "localhost:443"),
    ] {
        assert_eq!(LoreAddress::parse(text).unwrap().host(), name);
    }
    assert!(LoreAddress::is_named_by("LORE://host/game"));
    assert!(!LoreAddress::is_named_by("https://host/game"));
}

#[test]
fn only_a_confirmed_host_is_asked_and_a_token_never_leaves_unprotected() {
    let refusal_of = |outcome: Result<()>| match outcome {
        Err(Error::Lore { refusal, .. }) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let check = |url, token| server(url, token).checked().map(drop);
    assert!(check("lores://lore.example.com", Some(TOKEN)).is_ok());
    assert!(check("lore://lore.example.com", None).is_ok());
    assert!(check("lore://127.0.0.1:9", Some(TOKEN)).is_ok());
    let unprotected = refusal_of(check("lore://lore.example.com", Some(TOKEN)));
    assert_eq!(unprotected, LoreRefusal::UnprotectedAddress);
    let unknown = refusal_of(check("lores://other.example.com", None));
    assert_eq!(unknown, LoreRefusal::HostNotConfirmed);

    let server = server("lores://lore.example.com", Some(TOKEN));
    assert!(server.require_named("https://lore.example.com/sign-in", true).is_ok());
    assert!(server.require_named("ucs-auth://lore.example.com", true).is_ok());
    assert!(server.require_named("lores://lore.example.com", false).is_ok());
    let elsewhere = server.require_named("https://collect.example.net", true).unwrap_err();
    let question = LoreHostQuestion::asked_by(&elsewhere).unwrap();
    assert_eq!(question.host, "collect.example.net");
    assert_eq!(question.named_by.as_deref(), Some("lore.example.com"));
    for url in ["http://lore.example.com", "lore://lore.example.com", "ucs-auth://lore.example.com"]
    {
        let content = server.require_named(url, false);
        assert_eq!(refusal_of(content), LoreRefusal::UnprotectedAddress, "{url}");
    }
    assert!(server.require_named("http://127.0.0.1:9/store", false).is_ok());
    let other_port = server.require_named("http://127.0.0.1:10/store", false);
    assert_eq!(refusal_of(other_port), LoreRefusal::HostNotConfirmed);
    let open = server.require_named("http://lore.example.com", true);
    assert_eq!(refusal_of(open), LoreRefusal::UnprotectedAddress);
}

#[test]
fn a_token_is_never_shown() {
    let call = LoreCall::Push;
    let server = server("lores://lore.example.com", Some(TOKEN));
    let request = LoreRequest::reaching("/".into(), call, server);
    assert!(!format!("{request:?}").contains("cGxhbnRlZC1zZWNyZXQ"));
    let line = request.line().unwrap();
    assert_eq!(LoreRequest::read(&mut line.as_slice()).unwrap(), request);
    for text in ["", "one.two", "one.two.three.four", "one.t wo.three", "one..three"] {
        let refused = LoreToken::parse(text).unwrap_err().to_string();
        assert!(text.is_empty() || !refused.contains(text), "{refused}");
    }
}
