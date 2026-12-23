use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Barrier};

use shared_errors::{Error, TeamDocumentRejection};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use store::{
    append_team_change_after, create_team_document, list_provider_profiles, open_app_sql_store,
    open_peer_sql_store, put_provider_profile, read_team_log,
};

const CHILD_ROOT: &str = "GITVANE_TEST_SQL_DURABLE_CHILD_ROOT";
const TEAM_DOCUMENT: &str = "stack-edges";
const HEAD_RACE_ROUNDS: usize = 8;

struct ChildGuard {
    child: Child,
    finished: bool,
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn profile(id: u64) -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|https://api.github.com:443|{id}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: id.to_string(),
            login: format!("account-{id}"),
            api_origin: "https://api.github.com:443".into(),
            web_origin: "https://github.com:443".into(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

#[test]
fn independent_sql_workers_commit_barrier_coordinated_durable_writes() {
    let root = tempfile::tempdir().unwrap();
    let first = Arc::new(open_app_sql_store(root.path()).unwrap());
    let second = Arc::new(open_peer_sql_store(root.path()).unwrap());
    let barrier = Arc::new(Barrier::new(2));
    let (outcomes, receiver) = std::sync::mpsc::channel();
    let mut workers = Vec::new();
    for (store, value) in [(first, profile(1)), (second, profile(2))] {
        let barrier = Arc::clone(&barrier);
        let outcomes = outcomes.clone();
        workers.push(std::thread::spawn(move || {
            barrier.wait();
            outcomes.send(put_provider_profile(&store, &value)).unwrap();
        }));
    }
    drop(outcomes);
    for _ in 0..2 {
        receiver.recv().unwrap().unwrap();
    }
    for worker in workers {
        worker.join().unwrap();
    }
    let reopened = open_peer_sql_store(root.path()).unwrap();
    let loaded = list_provider_profiles(&reopened).unwrap();
    assert!(loaded.unavailable.is_empty());
    assert_eq!(loaded.profiles.len(), 2);
    assert!(loaded.profiles.iter().any(|value| value.account.account_id == "1"));
    assert!(loaded.profiles.iter().any(|value| value.account.account_id == "2"));
}

#[test]
fn second_process_shares_durable_sql_writes_while_parent_holds_cache_redb() {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let store = open_peer_sql_store(std::path::Path::new(&root)).unwrap();
        println!("\nready");
        std::io::stdout().flush().unwrap();
        let mut signal = [0];
        std::io::stdin().read_exact(&mut signal).unwrap();
        put_provider_profile(&store, &profile(10)).unwrap();
        println!("\ncommitted");
        std::io::stdout().flush().unwrap();
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let sql = open_app_sql_store(root.path()).unwrap();
    let _cache_owner = store::open_cache_store(root.path(), &store::CacheInstance::gui()).unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .arg("sql_durable_concurrency::second_process_shares_durable_sql_writes_while_parent_holds_cache_redb")
        .arg("--exact")
        .arg("--nocapture")
        .env(CHILD_ROOT, root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = ChildGuard { child, finished: false };
    let stdout = child.child.stdout.take().unwrap();
    let (lines, receiver) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let line = line.unwrap();
            if matches!(line.as_str(), "ready" | "committed") {
                lines.send(line).unwrap();
            }
        }
    });
    assert_eq!(receiver.recv().unwrap(), "ready");
    put_provider_profile(&sql, &profile(9)).unwrap();
    child.child.stdin.as_mut().unwrap().write_all(&[1]).unwrap();
    assert_eq!(receiver.recv().unwrap(), "committed");
    assert!(child.child.wait().unwrap().success());
    child.finished = true;
    reader.join().unwrap();
    let reopened = open_peer_sql_store(root.path()).unwrap();
    let loaded = list_provider_profiles(&reopened).unwrap();
    assert_eq!(loaded.profiles.len(), 2);
    assert!(loaded.profiles.iter().any(|profile| profile.account.account_id == "9"));
    assert!(loaded.profiles.iter().any(|profile| profile.account.account_id == "10"));
}

#[test]
fn two_writers_on_one_team_log_head_append_one_change_and_refuse_the_other() {
    let root = tempfile::tempdir().unwrap();
    let first = open_app_sql_store(root.path()).unwrap();
    let second = open_peer_sql_store(root.path()).unwrap();
    create_team_document(&first, TEAM_DOCUMENT, "repository", "created", b"created").unwrap();
    let mut expected = vec![b"created".to_vec()];
    for round in 0..HEAD_RACE_ROUNDS {
        let head = read_team_log(&first, TEAM_DOCUMENT).unwrap().head;
        assert_eq!(read_team_log(&second, TEAM_DOCUMENT).unwrap().head, head);
        let outcomes = std::thread::scope(|scope| {
            [(&first, "first"), (&second, "second")]
                .map(|(store, writer)| {
                    let change = format!("{writer}-{round}");
                    scope.spawn(move || {
                        let bytes = change.as_bytes();
                        append_team_change_after(store, TEAM_DOCUMENT, &change, bytes, head)
                            .map(|()| bytes.to_vec())
                    })
                })
                .map(|writer| writer.join().unwrap())
        });
        let winner = match outcomes {
            [Ok(winner), Err(Error::TeamDocument { reason })]
            | [Err(Error::TeamDocument { reason }), Ok(winner)] => {
                assert_eq!(reason, TeamDocumentRejection::ChangeLogMoved);
                winner
            }
            other => panic!("one writer must win and one must be refused: {other:?}"),
        };
        expected.push(winner);
        assert_eq!(read_team_log(&second, TEAM_DOCUMENT).unwrap().changes, expected);
    }
}
