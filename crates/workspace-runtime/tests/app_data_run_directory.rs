use shared_errors::Error;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_runtime::app_data::{app_data_dir, run_data_directory};

const OWNED_SENTINEL: &str = "owned-runtime-sentinel";

#[test]
fn owned_run_uses_the_owned_directory_and_never_the_shared_app_data_path() {
    let invocations = AtomicUsize::new(0);
    let resolved = run_data_directory(true, || {
        invocations.fetch_add(1, Ordering::SeqCst);
        Ok(PathBuf::from(OWNED_SENTINEL))
    })
    .expect("owned directory");
    assert_eq!(resolved, PathBuf::from(OWNED_SENTINEL));
    assert_eq!(invocations.load(Ordering::SeqCst), 1);
}

#[test]
fn local_run_uses_the_shared_app_data_path_and_never_the_owned_directory() {
    let invocations = AtomicUsize::new(0);
    let resolved = run_data_directory(false, || {
        invocations.fetch_add(1, Ordering::SeqCst);
        Ok(PathBuf::from(OWNED_SENTINEL))
    });
    assert_eq!(invocations.load(Ordering::SeqCst), 0);
    match (resolved, app_data_dir()) {
        (Ok(local), Ok(shared)) => {
            assert_eq!(local, shared);
            assert_ne!(local, PathBuf::from(OWNED_SENTINEL));
        }
        (Err(local), Err(shared)) => assert_eq!(local.to_string(), shared.to_string()),
        (local, shared) => panic!("local {local:?} diverges from shared {shared:?}"),
    }
}

#[test]
fn owned_directory_failure_is_propagated_not_replaced_by_the_shared_path() {
    let failure =
        run_data_directory(true, || Err(Error::Validation { reason: OWNED_SENTINEL.to_owned() }))
            .expect_err("owned failure");
    assert!(failure.to_string().contains(OWNED_SENTINEL));
}
