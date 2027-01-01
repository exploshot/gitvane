use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use engine_lore_wire::{
    LoreAction, LoreCall, LoreEntry, LoreHelper, LoreOutcome, LoreReply, LoreRequest,
    LoreWorkingTree, MAX_REPLY_BYTES, MAX_REQUEST_BYTES,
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
    LoreHelper { program, private, deadline, grace }.run(&request, &|| false)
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
    let tree = LoreWorkingTree { branch: None, staged_revision: None, entries: vec![entry] };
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
