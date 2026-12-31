#![cfg(target_os = "linux")]

use agents::microvm::linux::confinement::{
    HostConfinement, apparmor_active, share_sandboxed, user_namespaces_allowed,
};
use agents::microvm::linux::{
    CHILD_SIDECAR_FAILURE_ERRNO, LinuxSidecars, child_spawn_error, prepare_child,
};
use agents::microvm::session::{SessionArtifactFiles, SessionArtifacts};
use sha2::{Digest, Sha256};
use shared_errors::{Error, HostLayer, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::GuestArchitecture;
use shared_types::sidecar_manifest::SidecarName;
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn sidecars_below_a_folder_others_can_change_are_refused() {
    const READ_ONLY_EXECUTABLE_MODE: u32 = 0o555;
    const SHARED_MODE: u32 = 0o777;
    let fixture = tempfile::tempdir().expect("sidecar directory");
    for name in ["cloud-hypervisor", "virtiofsd"] {
        let path = fixture.path().join(name);
        std::fs::write(&path, b"untrusted executable").expect("sidecar");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(READ_ONLY_EXECUTABLE_MODE))
            .expect("read-only sidecar");
    }
    std::fs::set_permissions(fixture.path(), std::fs::Permissions::from_mode(SHARED_MODE))
        .expect("shared directory");
    let expected = if caller_can_trust_root_ownership() {
        (MicroVmStage::Artifact, MicroVmRefusal::SidecarChangeableByOthers)
    } else {
        layer(HostLayer::OrdinaryUser)
    };
    let result = LinuxSidecars::resolve(fixture.path(), GuestArchitecture::X86_64);
    assert_eq!(refusal(result), expected);
}

fn refusal<T>(result: Result<T>) -> (MicroVmStage, MicroVmRefusal) {
    match result {
        Err(Error::MicroVmRefused { stage, reason }) => (stage, reason),
        Err(error) => panic!("unexpected error: {error}"),
        Ok(_) => panic!("isolation was accepted"),
    }
}

fn caller_can_trust_root_ownership() -> bool {
    let uid_map = std::fs::read_to_string("/proc/self/uid_map").expect("caller id map");
    std::fs::metadata("/proc/self").expect("caller").uid() != 0
        && uid_map.split_ascii_whitespace().eq(["0", "0", "4294967295"])
}

#[test]
fn missing_or_relative_sidecars_are_refused() {
    let absent = if caller_can_trust_root_ownership() {
        (MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar)
    } else {
        layer(HostLayer::OrdinaryUser)
    };
    for (directory, expected) in [
        ("sidecars", (MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar)),
        ("/usr", absent),
        ("/usr/gitvane-missing-sidecars", absent),
    ] {
        let result = LinuxSidecars::resolve(Path::new(directory), GuestArchitecture::X86_64);
        assert_eq!(refusal(result), expected, "{directory}");
    }
}

#[test]
fn intact_guest_files_without_a_sidecar_directory_are_refused() {
    const GUEST_FILE_BYTES: &[u8] = b"guest file";
    let directory = tempfile::tempdir().expect("guest directory");
    let root = directory.path().canonicalize().expect("guest directory path");
    let [manifest, kernel, base_disk] = ["manifest", "kernel", "disk"].map(|name| {
        let path = root.join(name);
        std::fs::write(&path, GUEST_FILE_BYTES).expect("guest file");
        path
    });
    let bytes = GUEST_FILE_BYTES.len() as u64;
    let digest: [u8; 32] = Sha256::digest(GUEST_FILE_BYTES).into();
    let files = SessionArtifactFiles {
        manifest,
        manifest_bytes: bytes,
        kernel,
        kernel_sha256: digest,
        kernel_bytes: bytes,
        base_disk,
        base_disk_sha256: digest,
        base_disk_bytes: bytes,
    };
    let artifacts = SessionArtifacts::new(files, None, root).expect("guest artifacts");
    let manifest_digest = format!("{:x}", Sha256::digest(GUEST_FILE_BYTES));
    let result = artifacts.verify(GuestArchitecture::X86_64, &manifest_digest);
    assert_eq!(refusal(result), (MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar));
}

const FILTERED_IN_NAMESPACE: &str = "NoNewPrivs:\t1\nNSpid:\t812\t1\nSeccomp:\t2\n";
const FILTERED: &str = "NoNewPrivs:\t1\nNSpid:\t812\nSeccomp:\t2\nSeccomp_filters:\t1\n";
const UNPROTECTED: &str = "NoNewPrivs:\t0\nNSpid:\t812\nSeccomp:\t0\nSeccomp_filters:\t0\n";

fn text(value: &str) -> io::Result<String> {
    Ok(value.to_owned())
}

fn layer(layer: HostLayer) -> (MicroVmStage, MicroVmRefusal) {
    (MicroVmStage::Preflight, MicroVmRefusal::HostLayerMissing(layer))
}

#[test]
fn a_host_is_confined_by_apparmor_or_without_it_by_landlock() {
    assert!(apparmor_active(text("Y\n")).expect("AppArmor on"));
    assert!(!apparmor_active(text("N\n")).expect("AppArmor off"));
    assert!(!apparmor_active(Err(io::ErrorKind::NotFound.into())).expect("no AppArmor"));
    for unknown in [text("?"), Err(io::ErrorKind::PermissionDenied.into())] {
        assert_eq!(refusal(apparmor_active(unknown)), layer(HostLayer::AppArmorProfiles));
    }
    assert_eq!(HostConfinement::select(true, -1).expect("AppArmor"), HostConfinement::AppArmor);
    assert_eq!(HostConfinement::select(false, 3).expect("Landlock"), HostConfinement::Landlock);
    for abi in [-1, 2] {
        assert_eq!(refusal(HostConfinement::select(false, abi)), layer(HostLayer::Landlock));
    }
}

#[test]
fn with_apparmor_each_program_runs_only_under_its_own_enforced_profile() {
    use SidecarName::{CloudHypervisor, Virtiofsd};
    let cloud = "gitvane-cloud-hypervisor (enforce)\n";
    let share = "gitvane-virtiofsd (enforce)\n";
    for (program, label) in [(CloudHypervisor, cloud), (Virtiofsd, share)] {
        HostConfinement::AppArmor.check_label(program, label).expect("enforced profile");
        HostConfinement::Landlock.check_label(program, "unconfined_t").expect("other system");
    }
    for (program, label) in [
        (CloudHypervisor, share),
        (Virtiofsd, cloud),
        (Virtiofsd, "unconfined"),
        (Virtiofsd, "gitvane (enforce)"),
        (Virtiofsd, "gitvane-virtiofsd (complain)"),
        (Virtiofsd, "gitvane-virtiofsd//&unconfined (enforce)"),
    ] {
        let result = HostConfinement::AppArmor.check_label(program, label);
        assert_eq!(refusal(result), layer(HostLayer::AppArmorProfiles), "{label}");
    }
}

#[test]
fn cloud_hypervisor_counts_as_confined_only_with_its_own_protection() {
    use HostConfinement::{AppArmor, Landlock};
    for (confinement, leader, vmm, confined) in [
        (AppArmor, UNPROTECTED, FILTERED, true),
        (AppArmor, FILTERED, UNPROTECTED, false),
        (Landlock, FILTERED, FILTERED, true),
        (Landlock, UNPROTECTED, FILTERED, false),
        (Landlock, FILTERED, UNPROTECTED, false),
        (Landlock, "", "", false),
    ] {
        assert_eq!(confinement.vmm_confined(leader, vmm), confined, "{confinement:?} {leader}");
    }
}

#[test]
fn virtiofsd_counts_as_sandboxed_only_with_namespaces_seccomp_and_one_mapped_user() {
    const USER: u32 = 1000;
    let mapped = "         0       1000          1\n";
    assert!(share_sandboxed(FILTERED_IN_NAMESPACE, mapped, USER));
    assert!(!share_sandboxed(FILTERED, mapped, USER));
    assert!(!share_sandboxed("NSpid:\t812\t1\nSeccomp:\t0\n", mapped, USER));
    for other in ["", "0 0 4294967295", "0 1000 2", "1000 1000 1", "0 1001 1"] {
        assert!(!share_sandboxed(FILTERED_IN_NAMESPACE, other, USER), "{other}");
    }
}

#[test]
fn user_namespaces_are_refused_only_when_the_system_switches_them_off() {
    let absent = || Err(io::ErrorKind::NotFound.into());
    assert!(user_namespaces_allowed(text("63414\n"), absent()));
    assert!(user_namespaces_allowed(text("63414\n"), text("1\n")));
    assert!(!user_namespaces_allowed(text("63414\n"), text("0\n")));
    assert!(!user_namespaces_allowed(text("0\n"), absent()));
    assert!(!user_namespaces_allowed(absent(), absent()));
}

#[test]
fn a_child_that_fails_its_isolation_setup_is_a_typed_refusal() {
    let session = MicroVmSessionId::try_from("a1".repeat(16)).expect("session id");
    let isolation = (MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation);
    for (errno, expected) in [
        (
            CHILD_SIDECAR_FAILURE_ERRNO,
            (MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch),
        ),
        (libc::EACCES, isolation),
        (libc::EPERM, isolation),
    ] {
        let error = std::io::Error::from_raw_os_error(errno);
        let result = Err::<(), _>(child_spawn_error(&error, MicroVmStage::Boot, &session));
        assert_eq!(refusal(result), expected, "errno {errno}");
    }
    let other = std::io::Error::from_raw_os_error(libc::ENOENT);
    let error = child_spawn_error(&other, MicroVmStage::Boot, &session);
    assert!(matches!(error, Error::MicroVmFailed { .. }), "{error}");
}

#[test]
fn a_helper_that_lost_its_death_signal_still_ends_with_its_parent() {
    const PARENT: &str = "GITVANE_TEST_HELPER_PARENT";
    const NAME: &str =
        "linux_backend::a_helper_that_lost_its_death_signal_still_ends_with_its_parent";
    const READY: &str = "helper runs";
    const BOUND: Duration = Duration::from_secs(10);
    if std::env::var_os(PARENT).is_some() {
        let started = std::thread::spawn(|| {
            let mut helper = Command::new("setpriv");
            let script = format!("echo; echo {READY}; exec sleep 30");
            helper.args(["--pdeathsig", "clear", "sh", "-c", &script]);
            let lifeline = prepare_child(&mut helper, &[], None).expect("lifeline");
            (helper.spawn().expect("helper"), lifeline)
        });
        let (mut helper, _lifeline) = started.join().expect("starting thread");
        helper.wait().expect("helper exit");
        return;
    }
    let mut parent = Command::new(std::env::current_exe().expect("test program"))
        .args(["--exact", NAME, "--nocapture"])
        .env(PARENT, "1")
        .stdout(Stdio::piped())
        .spawn()
        .expect("parent");
    let mut output = BufReader::new(parent.stdout.take().expect("shared output"));
    let mut line = String::new();
    while line.trim_end() != READY {
        line.clear();
        assert_ne!(output.read_line(&mut line).expect("output"), 0, "the helper never ran");
    }
    parent.kill().expect("end the parent");
    parent.wait().expect("parent exit");
    let ended = Instant::now();
    output.read_to_string(&mut line).expect("output ends with its last holder");
    assert!(ended.elapsed() < BOUND, "the helper outlived its parent");
}
