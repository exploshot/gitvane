use std::ffi::OsStr;
use std::process::Command;
use std::sync::{Arc, OnceLock};

use ngg::desktop_workers::DesktopWorkers;

const ISOLATED_TEST_ENVIRONMENT: &str = "NGG_ISOLATED_TEST";
const SINGLE_TEST_POPULATION: &str = "running 1 test\n";
const SINGLE_TEST_PASSED: &str = "test result: ok. 1 passed;";

pub fn desktop_workers() -> Arc<DesktopWorkers> {
    static OWNER: OnceLock<Arc<DesktopWorkers>> = OnceLock::new();
    OWNER.get_or_init(|| ngg::desktop_workers::initialize().unwrap()).clone()
}

pub fn initialize_desktop_workers() {
    desktop_workers();
}

// see NGG-723: process-global state (desktop authority, repository grants,
// PATH, HOME) is shared by the consolidated binary; re-run in a fresh process.
pub fn delegated_to_isolated_process(test_name: &str) -> bool {
    if std::env::var_os(ISOLATED_TEST_ENVIRONMENT).as_deref() == Some(OsStr::new(test_name)) {
        return false;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture", "--test-threads=1"])
        .env(ISOLATED_TEST_ENVIRONMENT, test_name)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{test_name} failed in isolation:\n{stdout}\n{stderr}");
    assert!(stdout.contains(SINGLE_TEST_POPULATION), "{test_name} did not run:\n{stdout}");
    assert!(stdout.contains(SINGLE_TEST_PASSED), "{test_name} did not pass:\n{stdout}");
    true
}
