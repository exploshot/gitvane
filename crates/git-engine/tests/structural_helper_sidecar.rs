#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

use git_engine::structural_helper::{
    StructuralAttemptDecline, StructuralBlobs, StructuralResolution, configure_helper_executable,
    resolve_helper_path_for_executable, resolve_structurally,
};
use shared_errors::Error;

const HELPER_NAME: &str = "gitvane-structural-helper";
const UNSUPPORTED_PATH: &str = "file.txt";

#[test]
fn sidecar_resolution_requires_an_executable_sibling() {
    assert!(matches!(
        resolve_helper_path_for_executable(std::path::Path::new("ngg")),
        Err(Error::StructuralHelperUnavailable { reason: "running executable is unavailable", .. })
    ));
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory.path().join("ngg");
    let helper = directory.path().join(HELPER_NAME);
    fs::write(&executable, b"fixture").expect("write executable");

    assert!(matches!(
        resolve_helper_path_for_executable(&executable),
        Err(Error::StructuralHelperUnavailable { path, reason: "missing" }) if path == helper
    ));

    fs::write(&helper, b"fixture").expect("write helper");
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o644)).expect("remove execute bit");
    assert!(matches!(
        resolve_helper_path_for_executable(&executable),
        Err(Error::StructuralHelperUnavailable { path, reason: "not executable" }) if path == helper
    ));

    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).expect("mark executable");
    assert_eq!(resolve_helper_path_for_executable(&executable).expect("resolve sidecar"), helper);
}

#[test]
fn sidecar_resolution_follows_the_executable_release() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let releases = directory.path().join(".gv-releases");
    fs::create_dir(&releases).expect("create releases");
    for version in ["old", "new"] {
        let release = releases.join(version);
        fs::create_dir(&release).expect("create release");
        fs::write(release.join("gv"), version).expect("write executable");
        let helper = release.join(HELPER_NAME);
        fs::write(&helper, version).expect("write helper");
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).expect("mark executable");
    }
    let current = releases.join("current");
    symlink("old", &current).expect("link old release");
    let executable = directory.path().join("gv");
    symlink(".gv-releases/current/gv", &executable).expect("link executable");

    let running_executable = executable.canonicalize().expect("resolve running executable");
    let old_helper = resolve_helper_path_for_executable(&executable).expect("old helper");
    assert_eq!(old_helper, releases.join("old").join(HELPER_NAME));
    let replacement = releases.join("next");
    symlink("new", &replacement).expect("link new release");
    fs::rename(replacement, current).expect("switch release");
    let new_helper = resolve_helper_path_for_executable(&executable).expect("new helper");
    assert_eq!(new_helper, releases.join("new").join(HELPER_NAME));
    assert_eq!(
        resolve_helper_path_for_executable(&running_executable).expect("running release helper"),
        old_helper
    );
    assert_eq!(fs::read_to_string(old_helper).expect("old helper remains"), "old");
}

const ISOLATED_WORKER_ENV: &str = "GV_STRUCTURAL_SIDECAR_WORKER";
const ISOLATED_WORKER_VALUE: &str = "1";
const ISOLATED_TEST_NAME: &str =
    "structural_helper_sidecar::structural_resolution_reports_a_missing_sidecar";

#[test]
fn structural_resolution_reports_a_missing_sidecar() {
    if std::env::var(ISOLATED_WORKER_ENV).as_deref() == Ok(ISOLATED_WORKER_VALUE) {
        report_missing_sidecar_in_isolated_process();
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", ISOLATED_TEST_NAME, "--test-threads=1"])
        .env(ISOLATED_WORKER_ENV, ISOLATED_WORKER_VALUE)
        .output()
        .expect("run isolated sidecar test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}{}", String::from_utf8_lossy(&output.stderr));
    assert!(stdout.contains(&format!("test {ISOLATED_TEST_NAME} ... ok")), "{stdout}");
}

fn report_missing_sidecar_in_isolated_process() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory.path().join("ngg");
    let helper = directory.path().join(HELPER_NAME);
    fs::write(&executable, b"fixture").expect("write executable");
    configure_helper_executable(executable).expect("configure executable");
    let blobs = StructuralBlobs {
        path: "src/value.rs",
        base: b"fn value() -> i32 { 1 }\n",
        ours: b"fn value() -> i32 { 2 }\n",
        theirs: b"fn value() -> i32 { 3 }\n",
    };
    let unsupported = StructuralBlobs {
        path: UNSUPPORTED_PATH,
        base: blobs.base,
        ours: blobs.ours,
        theirs: blobs.theirs,
    };

    assert!(matches!(
        resolve_structurally(&unsupported),
        Ok(StructuralResolution::Declined(StructuralAttemptDecline::Unsupported))
    ));

    assert!(matches!(
        resolve_structurally(&blobs),
        Err(Error::StructuralHelperUnavailable { path, reason: "missing" }) if path == helper
    ));
}
