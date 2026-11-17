use std::{
    collections::BTreeSet,
    future::{Future, poll_fn},
    path::Path,
    sync::{Arc, mpsc},
    task::Poll,
    time::Duration,
};

use ngg::{
    error::{IpcError, IpcErrorCode},
    ipc::dispatch::{GitOperationKind, run_git_operation, run_repository_read},
};
use proc_macro2::TokenTree;
use shared_types::BranchRef;
use shared_types::DiffTarget;
use syn::visit::Visit;
use tauri::Manager;
use workspace_runtime::graph_cache::GraphCacheService;
use workspace_runtime::jobs::INTERACTIVE_READ_BUDGET;
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices};

#[tauri::command]
async fn repository_open_read(
    repo_path: String,
    operation: ReadOperation,
    graph_cache: tauri::State<'_, Arc<GraphCacheService>>,
) -> Result<ReadResult, IpcError> {
    run_repository_read(
        None,
        repo_path,
        operation,
        ReadServices {
            graph_cache: Some(Arc::clone(graph_cache.inner())),
            ..ReadServices::default()
        },
        None,
    )
    .await
}

async fn list_branches(repo_path: String) -> Result<Vec<BranchRef>, IpcError> {
    Ok(run_repository_read(
        None,
        repo_path,
        ReadOperation::Branches {},
        ReadServices::default(),
        None,
    )
    .await?
    .into_branches()?)
}

async fn get_repository_change_token(repo_path: String) -> Result<String, IpcError> {
    Ok(run_repository_read(
        None,
        repo_path,
        ReadOperation::ChangeToken {},
        ReadServices::default(),
        None,
    )
    .await?
    .into_change_token()?)
}

fn invoke_read(
    webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    repo_path: &str,
    operation: ReadOperation,
) -> Result<ReadResult, serde_json::Value> {
    let request = tauri::webview::InvokeRequest {
        cmd: "repository_open_read".into(),
        callback: tauri::ipc::CallbackFn(0),
        error: tauri::ipc::CallbackFn(1),
        url: "tauri://localhost".parse().expect("IPC URL"),
        body: tauri::ipc::InvokeBody::Json(serde_json::json!({
            "repoPath": repo_path,
            "operation": operation,
        })),
        headers: Default::default(),
        invoke_key: tauri::test::INVOKE_KEY.to_owned(),
    };
    tauri::test::get_ipc_response(webview, request).and_then(|body| {
        body.deserialize::<ReadResult>()
            .map_err(|error| serde_json::Value::String(error.to_string()))
    })
}

const TEST_DEADLINE: Duration = Duration::from_secs(10);
const WORKER_DEADLINE: Duration = Duration::from_secs(20);
const HEAVY_READ_SLOTS: usize = 2;
const READ_REMOTE_COUNT: usize = 53;
const READ_BRANCH_COUNT: usize = 64;
const READ_TRACKED_FILE_COUNT: usize = 5_000;
const READ_NESTED_DIRECTORY_COUNT: usize = 50;
const WARM_READ_COUNT: usize = 9;
const TIMED_READ_COUNT: usize = WARM_READ_COUNT;
const READ_FIXTURE_FILE: &str = "dirty.txt";
const READ_REMOTE_URL: &str = "https://example.test/fixture";

#[tokio::test]
async fn warm_registered_ipc_reads_serialize_under_budget_while_background_analysis_runs() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository");
    let repo = git2::Repository::init(&path).unwrap();
    std::fs::write(path.join(READ_FIXTURE_FILE), "original\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(READ_FIXTURE_FILE)).unwrap();
    for number in 0..READ_TRACKED_FILE_COUNT {
        let directory = path.join(format!("nested-{}", number % READ_NESTED_DIRECTORY_COUNT));
        std::fs::create_dir_all(&directory).unwrap();
        let file = format!("tracked-{number}.txt");
        std::fs::write(directory.join(&file), "unchanged\n").unwrap();
        index
            .add_path(Path::new(&format!(
                "nested-{}/{}",
                number % READ_NESTED_DIRECTORY_COUNT,
                file
            )))
            .unwrap();
    }
    assert_eq!(index.len(), READ_TRACKED_FILE_COUNT + 1);
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let head = repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).unwrap();
    for number in 0..READ_REMOTE_COUNT {
        repo.remote(&format!("remote-{number}"), READ_REMOTE_URL).unwrap();
    }
    for number in 0..READ_BRANCH_COUNT {
        repo.reference(&format!("refs/heads/branch-{number}"), head, false, "fixture").unwrap();
    }
    assert_eq!(repo.remotes().unwrap().len(), READ_REMOTE_COUNT);
    assert!(repo.branches(Some(git2::BranchType::Local)).unwrap().count() >= READ_BRANCH_COUNT);
    std::fs::write(path.join(READ_FIXTURE_FILE), "changed\n").unwrap();
    let identity = ngg::ipc::dispatch::repository_identity_from_directory(&path).unwrap();
    ngg::ipc::dispatch::grant_repository_to_scope(
        identity,
        &path,
        ngg::ipc::dispatch::GrantSource::UserDialog,
    )
    .unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = mpsc::channel();
    let background = tokio::spawn(run_git_operation(GitOperationKind::BackgroundRead, move || {
        entered.send(()).unwrap();
        waiting.recv_timeout(WORKER_DEADLINE).unwrap();
        Ok(())
    }));
    started.await.unwrap();
    let operations = [
        ReadOperation::ChangeToken {},
        ReadOperation::Branches {},
        ReadOperation::Remotes {},
        ReadOperation::Worktrees {},
        ReadOperation::CommitGraph { seed_filter: None },
        ReadOperation::Status {},
        ReadOperation::Diff { target: DiffTarget::WorkdirToIndex },
        ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false },
        ReadOperation::DiffFile {
            target: DiffTarget::WorkdirToIndex,
            path: READ_FIXTURE_FILE.to_owned(),
        },
    ];
    assert_eq!(operations.len(), WARM_READ_COUNT);
    let repo_path = path.to_str().unwrap().to_owned();
    let cache = Arc::new(store::open_in_memory().unwrap());
    let app = tauri::test::mock_builder()
        .invoke_handler(tauri::generate_handler![repository_open_read])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    assert!(app.manage(Arc::new(GraphCacheService::new(cache).unwrap())));
    let webview =
        tauri::WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap();
    for operation in &operations {
        let view = webview.clone();
        let path = repo_path.clone();
        let operation = operation.clone();
        let result = tokio::task::spawn_blocking(move || invoke_read(&view, &path, operation))
            .await
            .unwrap()
            .unwrap();
        assert!(!serde_json::to_vec(&result).unwrap().is_empty());
    }
    let timed = operations;
    assert_eq!(timed.len(), TIMED_READ_COUNT);
    let mut reads = tokio::task::JoinSet::new();
    for operation in timed {
        let label = format!("{operation:?}");
        let started = std::time::Instant::now();
        let path = repo_path.clone();
        let view = webview.clone();
        reads.spawn(async move {
            let result =
                tokio::task::spawn_blocking(move || invoke_read(&view, &path, operation)).await;
            let result = result.unwrap();
            let serialized = serde_json::to_vec(&result);
            (label, started.elapsed(), result, serialized)
        });
    }
    assert_eq!(reads.len(), TIMED_READ_COUNT);
    while let Some(completed) = reads.join_next().await {
        let (label, elapsed, result, serialized) = completed.unwrap();
        result.unwrap();
        assert!(!serialized.unwrap().is_empty());
        assert!(elapsed <= INTERACTIVE_READ_BUDGET, "{label}: {elapsed:?}");
    }
    release.send(()).unwrap();
    background.await.unwrap().unwrap();
}

const LIB_MODULE: &str = "src/lib.rs";
const COLLECT_COMMANDS_MACRO: &str = "collect_commands";
const REMOTE_CONNECTIONS_MODULE: &str = "remote_connections";
const REGISTERED_COMMAND_FLOOR: usize = 80;
const REMOTE_CONNECTION_COMMANDS: [&str; 10] = [
    "register_window",
    "connect",
    "close_window",
    "subscribe_remote_worker_output",
    "acknowledge_remote_worker_output",
    "list_ssh_config_hosts",
    "list_remote_directory",
    "remote_host_specs",
    "start_remote_clone",
    "cancel_remote_clone",
];
const REMOTE_CONNECTION_EXPORT_NAMES: [&str; 3] = ["registerWindow", "connect", "closeWindow"];
const REMOTE_WORKER_EXPORT_NAMES: [&str; 6] = [
    "listRemoteWorkerProfiles",
    "provisionRemoteWorkerResources",
    "launchRemoteWorker",
    "breakAgentWorktreeLease",
    "subscribeRemoteWorkerOutput",
    "acknowledgeRemoteWorkerOutput",
];
const REMOTE_WORKER_OUTPUT_CHANNEL: &str = "output: TAURI_CHANNEL<RemoteWorkerOutputEvent>";
const REMOTE_WORKER_EXPORT_TYPES: [&str; 7] = [
    "RemoteWorkerSubscription",
    "RemoteWorkerOrigin",
    "RemoteWorkerProfile",
    "RemoteWorkerLaunch",
    "RemoteWorkerOutputEvent",
    "RemoteWorkerOutputUpdate",
    "RemoteWorkerOutcome",
];
const REVIEW_ANALYSIS_COMMANDS: [&str; 13] = [
    "analyze_pull_request",
    "get_review_analysis_manifest",
    "get_review_analysis_page",
    "set_review_density",
    "get_review_density",
    "set_review_node_expanded",
    "set_review_nodes_expanded",
    "get_review_node_expansions",
    "rank_pull_request_inbox",
    "get_review_file_diff",
    "get_review_image_diff",
    "read_review_image_blob",
    "resolve_review_pull_request_id",
];
const REVIEW_ANALYSIS_EXPORT_NAMES: [&str; 13] = [
    "analyzePullRequest",
    "getReviewAnalysisManifest",
    "getReviewAnalysisPage",
    "setReviewDensity",
    "getReviewDensity",
    "setReviewNodeExpanded",
    "setReviewNodesExpanded",
    "getReviewNodeExpansions",
    "rankPullRequestInbox",
    "getReviewFileDiff",
    "getReviewImageDiff",
    "readReviewImageBlob",
    "resolveReviewPullRequestId",
];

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

#[test]
fn remote_worker_commands_and_output_channel_are_exported() {
    let exported = ngg::specta_builder()
        .export_str(ngg::specta_typescript_config())
        .unwrap_or_else(|error| panic!("specta export failed: {error}"));
    let commands: Vec<&str> = REMOTE_WORKER_EXPORT_NAMES
        .into_iter()
        .filter(|command| exported.contains(&format!("async {command}(")))
        .collect();
    assert_eq!(commands, REMOTE_WORKER_EXPORT_NAMES, "expected vs exported worker commands");
    assert!(exported.contains(REMOTE_WORKER_OUTPUT_CHANNEL), "worker output is not a channel");
    assert!(!exported.contains("remote-worker-output-event"), "worker output is still an event");
    let types: Vec<&str> = REMOTE_WORKER_EXPORT_TYPES
        .into_iter()
        .filter(|name| exported.contains(&format!("export type {name} =")))
        .collect();
    assert_eq!(types, REMOTE_WORKER_EXPORT_TYPES, "expected vs exported worker types");
}

#[test]
fn review_analysis_commands_are_registered_and_exported() {
    let paths = registered_command_paths();
    let registered: BTreeSet<String> = paths
        .iter()
        .filter(|path| path.first().map(String::as_str) == Some("review_analysis_commands"))
        .filter_map(|path| path.last().cloned())
        .collect();
    assert_eq!(
        registered,
        REVIEW_ANALYSIS_COMMANDS
            .iter()
            .map(|command| (*command).to_owned())
            .collect::<BTreeSet<_>>(),
        "review analysis commands must remain in the Tauri dispatcher"
    );
    let exported = ngg::specta_builder()
        .export_str(ngg::specta_typescript_config())
        .unwrap_or_else(|error| panic!("specta export failed: {error}"));
    for command in REVIEW_ANALYSIS_EXPORT_NAMES {
        assert!(
            exported.contains(&format!("async {command}(")),
            "specta did not export the `{command}` review analysis binding"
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
    let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut held = Vec::new();
    for _ in 0..HEAVY_READ_SLOTS {
        let (release_tx, release_rx) = mpsc::channel();
        let started_tx = started_tx.clone();
        let worker = tokio::spawn(run_git_operation(GitOperationKind::HeavyRead, move || {
            started_tx.send(()).expect("report held worker start");
            release_rx.recv_timeout(WORKER_DEADLINE).expect("release held worker");
            Ok(())
        }));
        held.push((release_tx, worker));
    }
    tokio::time::timeout(TEST_DEADLINE, async {
        for _ in 0..held.len() {
            started_rx.recv().await.expect("held worker reports start");
        }
    })
    .await
    .expect("held workers start");

    let (waiting_tx, waiting_rx) = mpsc::channel();
    let mut waiting = Box::pin(run_git_operation(GitOperationKind::HeavyRead, move || {
        waiting_tx.send(()).expect("report waiting worker start");
        Ok(())
    }));
    poll_fn(|context| {
        assert!(waiting.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(matches!(waiting_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));

    let (abandoned_release, abandoned_worker) = held.remove(0);
    abandoned_worker.abort();
    assert!(abandoned_worker.await.expect_err("caller task cancelled").is_cancelled());
    poll_fn(|context| {
        assert!(waiting.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(matches!(waiting_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    abandoned_release.send(()).expect("abandoned worker still awaiting release");
    let (other_release, other_worker) = held.pop().expect("other held worker exists");
    other_release.send(()).expect("other worker still awaiting release");
    tokio::time::timeout(TEST_DEADLINE, waiting)
        .await
        .expect("waiting worker obtains a released slot")
        .expect("waiting worker completes");
    waiting_rx.try_recv().expect("exactly one waiting worker started");
    assert!(matches!(waiting_rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
    other_worker.await.expect("other worker task").expect("other worker completed");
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

#[test]
fn desktop_mutation_tests_are_registered_only_in_the_integration_target() {
    let dispatch = syn::parse_file(include_str!("../src/ipc/dispatch.rs")).unwrap();
    assert!(!dispatch.items.is_empty());
    let inline = dispatch.items.iter().filter_map(|item| match item {
        syn::Item::Mod(module) => Some(module.ident.to_string()),
        _ => None,
    });
    assert!(!inline.into_iter().any(|name| {
        name == "desktop_mutation_tests" || name == "stack_mutation_identity_tests"
    }));

    let target = syn::parse_file(include_str!("ngg/main.rs")).unwrap();
    assert!(!target.items.is_empty());
    let registered = target.items.iter().filter(
        |item| matches!(item, syn::Item::Mod(module) if module.ident == "desktop_mutations"),
    );
    assert_eq!(registered.count(), 1);
}

#[test]
fn dispatch_has_no_inline_tests_and_registers_the_moved_integration_modules() {
    let source = include_str!("../src/ipc/dispatch.rs");
    let dispatch = syn::parse_file(source).unwrap();
    assert!(!dispatch.items.is_empty());
    assert!(!source.contains("#[cfg(test)]"));

    let target = syn::parse_file(include_str!("ngg/main.rs")).unwrap();
    let moved = ["admitted_worktree_lookup", "history_status_dispatch", "indexed_read_dispatch"];
    for name in moved {
        let registered = target
            .items
            .iter()
            .filter(|item| matches!(item, syn::Item::Mod(module) if module.ident == name))
            .count();
        assert_eq!(registered, 1, "{name} must be registered exactly once");
    }
}
