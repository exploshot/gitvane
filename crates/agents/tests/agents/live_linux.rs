#![cfg(target_os = "linux")]

use std::{
    ffi::OsString,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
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

#[test]
#[ignore]
fn live_linux_guest_true_and_device_probe() {
    let root = tempfile::tempdir().expect("fixture");
    let runtime = root.path().join("runtime");
    let share = root.path().join("worktree");
    fs::create_dir(&runtime).expect("runtime");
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
}
