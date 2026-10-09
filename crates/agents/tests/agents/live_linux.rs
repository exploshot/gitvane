#![cfg(target_os = "linux")]

use std::{
    ffi::OsString,
    fs::{self, File},
    io::Read,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use agents::{
    GuestTask, WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile,
    microvm::{
        backend::{
            BackendSpec, DevicePlan, GuestArtifacts, GuestResources, MIN_MEMORY_BYTES, MIN_VCPUS,
            RELAY_PORT,
        },
        linux::{LinuxBackend, LinuxSidecars},
        task_protocol::{GuestTaskProtocol, write_request},
    },
};
use sha2::{Digest, Sha256};
use shared_errors::MicroVmSessionId;
use shared_types::microvm::{GuestArchitecture, GuestExit, SessionEvent};

const SESSION_ID: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
const SCRATCH_BYTES: u64 = 512 * 1024 * 1024;
const TASK_TIMEOUT: Duration = Duration::from_secs(60);
const STOP_GRACE: Duration = Duration::from_secs(5);
const OUTPUT_UPDATES: usize = 8;
const HASH_BUFFER_BYTES: usize = 64 * 1024;
const DIGEST_BYTES: usize = 32;
const SUCCESS_EXIT_CODE: i32 = 0;
const PRIVATE_RUNTIME_MODE: u32 = 0o700;
const PERMISSION_BITS: u32 = 0o777;
const PACKAGED_APP: &str = "/usr/bin/ngg";
const APP_PROFILE_NAME: &str = "gitvane";
const APP_PROFILE: &str = "gitvane (enforce)";
const UNCONFINED_PROFILE: &str = "unconfined";
const APPARMOR_EXECUTABLE: &str = "aa-exec";
const PROFILE_CHILD_ENV: &str = "NGG_MICROVM_PROFILE_CHILD";
const PROFILE_CHILD_VALUE: &str = "1";
const PROFILE_PROOF_ENV: &str = "NGG_MICROVM_PROFILE_PROOF";
const PROFILE_PROOF_FILE: &str = "guest-probe-profile";
const LIVE_TEST_NAME: &str = "live_linux::live_linux_packaged_profile_guest_true_and_device_probe";
const GUEST_PROBE: &str = "set -- /sys/class/net/*; [ \"$#\" -eq 1 ] && [ \"$1\" = /sys/class/net/lo ] && [ -b /dev/vda ] && [ -b /dev/vdb ] && [ ! -e /dev/vdc ] && [ ! -e /dev/kvm ] && exec /bin/true";

fn required(name: &str) -> PathBuf {
    PathBuf::from(std::env::var(name).expect("required Linux smoke artifact"))
}

fn digest(path: &Path) -> [u8; DIGEST_BYTES] {
    let mut file = File::open(path).expect("artifact");
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    loop {
        let count = file.read(&mut buffer).expect("artifact bytes");
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    hasher.finalize().into()
}

fn child_profile(identity: &serde_json::Value, child: &str) -> String {
    let pid = identity[child]["pid"].as_u64().expect("child PID");
    fs::read_to_string(format!("/proc/{pid}/attr/current"))
        .expect("child AppArmor profile")
        .trim_end()
        .to_owned()
}

fn private_runtime(root: &Path) -> PathBuf {
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).expect("runtime");
    fs::set_permissions(&runtime, fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .expect("runtime mode");
    runtime
}

fn current_profile(pid: u32) -> String {
    fs::read_to_string(format!("/proc/{pid}/attr/current"))
        .expect("AppArmor profile")
        .trim_end()
        .to_owned()
}

fn packaged_app_profile() -> String {
    let mut app = Command::new(PACKAGED_APP)
        .arg(git_engine::structural_helper::HELPER_ARGUMENT)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("packaged app launch");
    let profile = fs::read_to_string(format!("/proc/{}/attr/current", app.id()));
    app.kill().expect("stop packaged app probe");
    app.wait().expect("reap packaged app probe");
    profile.expect("packaged app AppArmor profile").trim_end().to_owned()
}

#[test]
fn live_linux_runtime_fixture_uses_private_mode() {
    let root = tempfile::tempdir().expect("fixture");
    let runtime = private_runtime(root.path());
    let mode = fs::metadata(runtime).expect("runtime metadata").mode() & PERMISSION_BITS;
    assert_eq!(mode, PRIVATE_RUNTIME_MODE);
}

#[test]
#[ignore]
fn live_linux_packaged_profile_guest_true_and_device_probe() {
    if std::env::var_os(PROFILE_CHILD_ENV).is_none() {
        assert_eq!(current_profile(std::process::id()), UNCONFINED_PROFILE);
        let app_profile = packaged_app_profile();
        println!("packaged app AppArmor: {app_profile}");
        assert_eq!(app_profile, APP_PROFILE);
        let test_binary = std::env::current_exe().expect("integration test executable");
        let root = tempfile::tempdir().expect("profile proof directory");
        let proof = root.path().join(PROFILE_PROOF_FILE);
        let status = Command::new(APPARMOR_EXECUTABLE)
            .arg("-p")
            .arg(APP_PROFILE_NAME)
            .arg("--")
            .arg(test_binary)
            .args(["--ignored", "--exact", LIVE_TEST_NAME, "--nocapture"])
            .env(PROFILE_CHILD_ENV, PROFILE_CHILD_VALUE)
            .env(PROFILE_PROOF_ENV, &proof)
            .status()
            .expect("run smoke in packaged app profile");
        assert!(status.success());
        assert_eq!(fs::read_to_string(proof).expect("guest smoke proof"), APP_PROFILE);
        return;
    }
    let profile = current_profile(std::process::id());
    println!("guest smoke AppArmor: {profile}");
    assert_eq!(profile, APP_PROFILE);
    let root = tempfile::tempdir().expect("fixture");
    let runtime = private_runtime(root.path());
    let share = root.path().join("worktree");
    fs::create_dir(&share).expect("worktree");
    let scratch = root.path().join("scratch.img");
    File::create(&scratch).expect("scratch").set_len(SCRATCH_BYTES).expect("scratch length");
    let kernel = required("NGG_MICROVM_BENCH_KERNEL");
    let rootfs = required("NGG_MICROVM_BENCH_ROOTFS");
    let sidecar_dir = required("NGG_MICROVM_BENCH_SIDECAR_DIR");
    let arch = if cfg!(target_arch = "aarch64") {
        GuestArchitecture::Aarch64
    } else {
        GuestArchitecture::X86_64
    };
    let sidecars = LinuxSidecars::resolve(&sidecar_dir, arch).expect("verified sidecars");
    let spec = BackendSpec::new(
        MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session ID"),
        arch,
        GuestArtifacts {
            kernel: kernel.clone(),
            kernel_sha256: digest(&kernel),
            base_disk: rootfs.clone(),
            base_disk_sha256: digest(&rootfs),
            scratch_disk: scratch,
        },
        share,
        GuestResources {
            vcpus: MIN_VCPUS,
            memory_bytes: MIN_MEMORY_BYTES,
            scratch_bytes: SCRATCH_BYTES,
        },
    )
    .expect("backend spec");
    let plan = DevicePlan::from_spec(&spec).expect("device plan");
    let handle = LinuxBackend::start(&plan, &sidecars, &runtime).expect("real Linux driver");
    let identity: serde_json::Value = serde_json::from_str(
        &handle.recovery_identity().expect("identity").expect("Linux identity"),
    )
    .expect("identity JSON");
    let probes = [
        ("vm", "gitvane-cloud-hypervisor (enforce)"),
        ("virtiofsd", "gitvane-virtiofsd (enforce)"),
    ];
    let child_count = identity
        .as_object()
        .expect("Linux recovery identity")
        .keys()
        .filter(|key| key.as_str() == "vm" || key.as_str() == "virtiofsd")
        .count();
    assert_eq!(child_count, probes.len());
    for (child, expected) in probes {
        let current = child_profile(&identity, child);
        println!("{child} AppArmor: {current}");
        assert_eq!(current, expected);
    }
    let profile = WorkerProcessProfile::new(
        PathBuf::from("/bin/sh"),
        vec![OsString::from("-c"), OsString::from(GUEST_PROBE)],
        Vec::new(),
    )
    .expect("guest shell profile");
    let task = GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: TASK_TIMEOUT,
            termination_grace: STOP_GRACE,
            drain_deadline: STOP_GRACE,
            output_updates: OUTPUT_UPDATES,
        },
    })
    .expect("guest task");
    let mut stream = handle.connect_vsock(RELAY_PORT).expect("guest task service");
    write_request(&mut stream, &task).expect("task request");
    let mut protocol = GuestTaskProtocol::new();
    protocol.acknowledge(&mut stream).expect("task acknowledgement");
    let deadline = Instant::now() + TASK_TIMEOUT;
    let (exit, residue) = loop {
        let (event, residue) = protocol.next(&mut stream, deadline).expect("task event");
        if let SessionEvent::Exited { outcome, .. } = event {
            break (outcome, residue);
        }
    };
    println!("guest task exit: {exit:?}; residue: {residue}");
    assert_eq!(exit, GuestExit::Code { code: SUCCESS_EXIT_CODE });
    assert!(!residue);
    handle.stop(STOP_GRACE).expect("stop VM");
    fs::write(required(PROFILE_PROOF_ENV), APP_PROFILE).expect("guest smoke proof");
}
