use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use syn::visit::Visit;

const ASYNC_RESPONSE_DEADLINE: Duration = Duration::from_secs(5);

struct BlockingCallVisitor<'a> {
    blocking_depth: usize,
    target_method: &'a str,
    inside: usize,
    outside: usize,
}

impl<'ast> Visit<'ast> for BlockingCallVisitor<'_> {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        let is_blocking = matches!(call.func.as_ref(), syn::Expr::Path(path)
            if path.path.segments.last().is_some_and(|segment| segment.ident == "blocking_ipc"));
        if matches!(call.func.as_ref(), syn::Expr::Path(path)
            if path.path.segments.last().is_some_and(|segment| segment.ident == self.target_method))
        {
            if self.blocking_depth > 0 {
                self.inside += 1;
            } else {
                self.outside += 1;
            }
        }
        if is_blocking {
            self.blocking_depth += 1;
        }
        syn::visit::visit_expr_call(self, call);
        if is_blocking {
            self.blocking_depth -= 1;
        }
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == self.target_method {
            if self.blocking_depth > 0 {
                self.inside += 1;
            } else {
                self.outside += 1;
            }
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

fn assert_method_runs_in_blocking_ipc(source: &str, function_name: &str, method_name: &str) {
    let file = syn::parse_file(source).expect("Rust source parses");
    let function = file
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == function_name => Some(function),
            _ => None,
        })
        .expect("IPC handler exists");
    let mut visitor = BlockingCallVisitor {
        blocking_depth: 0,
        target_method: method_name,
        inside: 0,
        outside: 0,
    };
    visitor.visit_block(&function.block);
    assert!(visitor.inside >= 1, "{function_name} must dispatch {method_name} to blocking IPC");
    assert_eq!(visitor.outside, 0, "{function_name} runs {method_name} on the async thread");
}

#[test]
fn repository_path_resolution_runs_inside_blocking_ipc() {
    let source = include_str!("../src/ipc/mod.rs");
    assert_method_runs_in_blocking_ipc(source, "open_repository", "open_repository");
    assert_method_runs_in_blocking_ipc(
        source,
        "canonicalize_repository_path",
        "canonicalize_repository_path",
    );
    assert_method_runs_in_blocking_ipc(
        source,
        "clone_destination_from_selection",
        "canonicalize_picked_directory",
    );
}

#[test]
fn local_clone_setup_runs_inside_blocking_ipc() {
    assert_method_runs_in_blocking_ipc(
        include_str!("../src/local_clone.rs"),
        "start_local_clone",
        "start_with_store",
    );
}

#[test]
fn review_settings_use_the_shared_blocking_ipc_helper() {
    let source = include_str!("../src/review_analysis_commands.rs");
    let file = syn::parse_file(source).expect("review analysis source parses");
    let function = file
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == "stored_review_order_rules" => {
                Some(function)
            }
            _ => None,
        })
        .expect("review settings loader exists");
    struct CallNames(Vec<String>);
    impl<'ast> Visit<'ast> for CallNames {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if let syn::Expr::Path(path) = call.func.as_ref()
                && let Some(segment) = path.path.segments.last()
            {
                self.0.push(segment.ident.to_string());
            }
            syn::visit::visit_expr_call(self, call);
        }
    }
    let mut calls = CallNames(Vec::new());
    calls.visit_block(&function.block);
    assert!(calls.0.iter().any(|name| name == "blocking_ipc"));
    assert!(!calls.0.iter().any(|name| name == "blocking_store"));
}

#[tokio::test(flavor = "current_thread")]
async fn blocking_filesystem_work_leaves_the_async_runtime_responsive() {
    let directory = tempfile::tempdir().expect("repository directory");
    let path = directory.path().to_str().expect("UTF-8 directory").to_owned();
    let expected = directory.path().canonicalize().expect("canonical directory");
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let timed_out = Arc::new(AtomicBool::new(false));
    let watchdog_timed_out = Arc::clone(&timed_out);
    let watchdog_release = release_tx.clone();
    let watchdog = std::thread::spawn(move || {
        if done_rx.recv_timeout(ASYNC_RESPONSE_DEADLINE).is_err() {
            watchdog_timed_out.store(true, Ordering::SeqCst);
            watchdog_release.send(()).expect("release blocking work after timeout");
        }
    });
    let work = tokio::spawn(async move {
        ngg::ipc::blocking_ipc(move || {
            started_tx.send(()).expect("signal blocking work started");
            release_rx.recv().expect("wait for filesystem work");
            Ok(())
        })
        .await
    });

    started_rx.await.expect("blocking work started");
    let resolved = ngg::ipc::canonicalize_repository_path(path)
        .await
        .expect("unrelated path handler completed");
    assert_eq!(resolved, expected.to_str().expect("UTF-8 canonical directory"));
    release_tx.send(()).expect("release blocking work");
    done_tx.send(()).expect("stop watchdog");
    watchdog.join().expect("watchdog joined");
    assert!(!timed_out.load(Ordering::SeqCst));

    work.await.expect("blocking task joined").expect("blocking task succeeded");
}
