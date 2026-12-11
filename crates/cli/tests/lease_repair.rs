use crate::common;
use std::process::Command;

#[test]
fn agent_lease_repair_dry_run_reports_healthy_without_creating_lease_files() {
    let fixture = common::repository();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .args(["agent", "lease", "repair", "--dry-run"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "Lease control: healthy; unchanged\n");
    assert!(!fixture.path.join(".git/gitvane-lease.lock").exists());
    assert!(!fixture.path.join(".git/gitvane-lease-control").exists());
}
