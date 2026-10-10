#![cfg(target_os = "linux")]

use std::{fs, process::Command};

const PACKAGED_APP: &str = "/usr/bin/ngg";
const PACKAGED_PROBE_ARGUMENT: &str = "--gitvane-packaged-linux-probe";
const UNCONFINED_PROFILE: &str = "unconfined";
const REPORT_LINES: usize = 4;
const APP_PROFILE_LINE: &str = "app: gitvane (enforce)";
const VM_PROFILE_LINE: &str = "vm: gitvane-cloud-hypervisor (enforce)";
const VIRTIO_PROFILE_LINE: &str = "virtiofsd: gitvane-virtiofsd (enforce)";
const GUEST_EXIT_LINE: &str = "guest exit: Code { code: 0 }";

fn current_profile() -> String {
    fs::read_to_string(format!("/proc/{}/attr/current", std::process::id()))
        .expect("AppArmor profile")
        .trim_end()
        .to_owned()
}

#[test]
#[ignore]
fn live_linux_packaged_profile_guest_true_and_device_probe() {
    assert_eq!(current_profile(), UNCONFINED_PROFILE);
    let output = Command::new(PACKAGED_APP)
        .arg(PACKAGED_PROBE_ARGUMENT)
        .env_remove("GITVANE_RESOURCE_DIR")
        .env_remove("APPDIR")
        .env_remove("NGG_MICROVM_BENCH_KERNEL")
        .env_remove("NGG_MICROVM_BENCH_ROOTFS")
        .env_remove("NGG_MICROVM_BENCH_SIDECAR_DIR")
        .output()
        .expect("packaged app launch");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8(output.stdout).expect("probe report");
    let lines: Vec<_> = stdout.lines().collect();
    assert!(!lines.is_empty());
    assert_eq!(lines.len(), REPORT_LINES);
    assert_eq!(
        lines.as_slice(),
        &[APP_PROFILE_LINE, VM_PROFILE_LINE, VIRTIO_PROFILE_LINE, GUEST_EXIT_LINE]
    );
}
