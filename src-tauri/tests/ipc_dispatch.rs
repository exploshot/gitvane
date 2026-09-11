use std::{
    collections::BTreeSet,
    future::{poll_fn, Future},
    path::Path,
    sync::mpsc,
    task::Poll,
    time::Duration,
};

use ngg::{
    error::IpcErrorCode,
    ipc::{
        dispatch::{run_git_operation, GitOperationKind},
        get_repository_change_token, list_branches,
    },
};
use proc_macro2::TokenTree;
use syn::visit::Visit;

const TEST_DEADLINE: Duration = Duration::from_secs(10);
const WORKER_DEADLINE: Duration = Duration::from_secs(20);

const LIB_MODULE: &str = "src/lib.rs";
const COLLECT_COMMANDS_MACRO: &str = "collect_commands";
const REMOTE_CONNECTIONS_MODULE: &str = "remote_connections";
const REGISTERED_COMMAND_FLOOR: usize = 80;
const REMOTE_CONNECTION_COMMANDS: [&str; 8] = [
    "register_window",
    "connect",
    "close_window",
    "list_ssh_config_hosts",
    "list_remote_directory",
    "remote_host_specs",
    "start_remote_clone",
    "cancel_remote_clone",
];
const REMOTE_CONNECTION_EXPORT_NAMES: [&str; 3] = ["registerWindow", "connect", "closeWindow"];

#[derive(Default)]
struct RegisteredCommandPaths {
    paths: Vec<Vec<String>>,
}

impl<'ast> Visit<'ast> for RegisteredCommandPaths {
    fn visit_macro(&mut self, invocation: &'ast syn::Macro) {
        let named =
            invocation.path.segments.last().is_some_and(|s| s.ident == COLLECT_COMMANDS_MACRO);
        if named {
            let mut path: Vec<String> = Vec::new();
            for tree in invocation.tokens.clone() {
                match tree {
                    TokenTree::Ident(ident) => path.push(ident.to_string()),
                    TokenTree::Punct(punct) if punct.as_char() == ':' => {}
                    TokenTree::Punct(punct) if punct.as_char() == ',' => {
                        if !path.is_empty() {
                            self.paths.push(std::mem::take(&mut path));
                        }
                    }
                    other => panic!(
                        "{COLLECT_COMMANDS_MACRO}! in {LIB_MODULE} contains the token `{other}`, \
                         which this test cannot resolve to a command path"
                    ),
                }
            }
            if !path.is_empty() {
                self.paths.push(path);
            }
        }
        syn::visit::visit_macro(self, invocation);
    }
}

fn registered_command_paths() -> Vec<Vec<String>> {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let text = std::fs::read_to_string(Path::new(manifest_dir).join(LIB_MODULE))
        .unwrap_or_else(|error| panic!("{LIB_MODULE} is unreadable: {error}"));
    let file = syn::parse_file(&text)
        .unwrap_or_else(|error| panic!("{LIB_MODULE} does not parse as Rust: {error}"));
    let mut visitor = RegisteredCommandPaths::default();
    visitor.visit_file(&file);
    visitor.paths
}

#[test]
fn remote_commands_are_registered_and_dispatch() {
    let paths = registered_command_paths();
    assert!(
        paths.len() >= REGISTERED_COMMAND_FLOOR,
        "only {} commands are registered in {LIB_MODULE}'s {COLLECT_COMMANDS_MACRO}!; expected \
         at least {REGISTERED_COMMAND_FLOOR}, a floor independent of the exact count so a \
         truncated macro invocation cannot pass silently",
        paths.len()
    );
    let remote: BTreeSet<String> = paths
        .iter()
        .filter(|path| path.first().map(String::as_str) == Some(REMOTE_CONNECTIONS_MODULE))
        .filter_map(|path| path.last().cloned())
        .collect();
    assert_eq!(
        remote,
        REMOTE_CONNECTION_COMMANDS.iter().map(|name| (*name).to_owned()).collect::<BTreeSet<_>>(),
        "the {REMOTE_CONNECTIONS_MODULE} commands registered in {LIB_MODULE} moved; update \
         REMOTE_CONNECTION_COMMANDS deliberately rather than letting registration drift"
    );

    let exported =
        ngg::specta_builder().export_str(ngg::specta_typescript_config()).unwrap_or_else(|error| {
            panic!("specta export of the registered IPC surface failed: {error}")
        });
    for command in REMOTE_CONNECTION_EXPORT_NAMES {
        assert!(
            exported.contains(&format!("async {command}(")),
            "specta did not export a `{command}` binding even though it is registered in \
             {COLLECT_COMMANDS_MACRO}!; a parameter or return type is not fully \
             specta::Type-compatible"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_heavy_read_leaves_the_runtime_and_ordinary_commands_responsive() {
    let runtime_thread = std::thread::current().id();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let heavy = tokio::spawn(run_git_operation(GitOperationKind::HeavyRead, move || {
        started_tx.send(std::thread::current().id()).expect("report worker thread");
        release_rx.recv_timeout(WORKER_DEADLINE).expect("release worker");
        Ok(())
    }));
    let worker_thread = tokio::time::timeout(TEST_DEADLINE, started_rx)
        .await
        .expect("blocking work must not occupy the runtime thread")
        .expect("worker started");
    assert_ne!(runtime_thread, worker_thread);

    let error = tokio::time::timeout(TEST_DEADLINE, list_branches(String::new()))
        .await
        .expect("ordinary IPC must respond while a heavy read is held")
        .expect_err("empty repository is rejected");
    assert!(matches!(error.code, IpcErrorCode::RepositoryUriInvalid));
    let error = tokio::time::timeout(TEST_DEADLINE, get_repository_change_token(String::new()))
        .await
        .expect("change-token IPC must respond while a heavy read is held")
        .expect_err("empty repository is rejected");
    assert!(matches!(error.code, IpcErrorCode::RepositoryUriInvalid));
    release_tx.send(()).expect("worker still awaiting release");
    heavy.await.expect("dispatcher task").expect("heavy read completed");
}

#[tokio::test(flavor = "current_thread")]
async fn abandoning_a_heavy_read_does_not_release_its_slot_before_work_finishes() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let first = tokio::spawn(run_git_operation(GitOperationKind::HeavyRead, move || {
        started_tx.send(()).expect("report first worker start");
        release_rx.recv_timeout(WORKER_DEADLINE).expect("release first worker");
        Ok(())
    }));
    tokio::time::timeout(TEST_DEADLINE, started_rx)
        .await
        .expect("first worker starts")
        .expect("first worker reports start");

    let (second_tx, second_rx) = mpsc::channel();
    let mut second = Box::pin(run_git_operation(GitOperationKind::HeavyRead, move || {
        second_tx.send(()).expect("report second worker start");
        Ok(())
    }));
    poll_fn(|context| {
        assert!(second.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(matches!(second_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));

    first.abort();
    assert!(first.await.expect_err("caller task cancelled").is_cancelled());
    poll_fn(|context| {
        assert!(second.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(matches!(second_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    release_tx.send(()).expect("first worker still awaiting release");
    tokio::time::timeout(TEST_DEADLINE, second)
        .await
        .expect("second worker obtains the released slot")
        .expect("second worker completes");
    second_rx.try_recv().expect("exactly one second worker started");
    assert!(matches!(second_rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
}

#[tokio::test]
async fn worker_errors_keep_their_typed_code_and_message() {
    let message = "invalid repository request";
    let error = run_git_operation::<(), _>(GitOperationKind::Read, move || {
        Err(shared_errors::Error::Validation { reason: message.to_string() })
    })
    .await
    .expect_err("worker validation must propagate");
    assert!(matches!(error.code, IpcErrorCode::Validation));
    assert!(error.message.contains(message));
}

#[tokio::test]
async fn a_failed_worker_returns_a_typed_ipc_error_and_keeps_the_dispatcher_usable() {
    let error = run_git_operation::<(), _>(GitOperationKind::Read, || {
        panic!("synthetic worker failure");
    })
    .await
    .expect_err("worker panic must cross IPC as an error");
    assert!(matches!(error.code, IpcErrorCode::Ipc));
    assert!(!error.message.contains("synthetic worker failure"));
    run_git_operation(GitOperationKind::Read, || Ok(())).await.expect("dispatcher remains usable");
}
