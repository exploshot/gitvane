use super::measurement_harness as harness;
use agents::microvm::backend::{SnapshotFallbackReason, VmStartKind};

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use harness::{
    ArtifactDigests, ArtifactSizes, HostFacts, HostProbe, MeasurementClock, MeasurementError,
    MeasurementFuture, MeasurementResult, MeasurementSpec, NativeResourceProbe, ResourceProbe,
    ResourceSnapshot, SessionCycle, measure_microvm,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, TeardownResidue, microvm::ResidueKind};

const CYCLES: usize = 3;
const DEFAULT_WARM_CYCLES: usize = harness::DEFAULT_LIVE_CYCLES - 1;
const TICK_NANOS: u64 = 7;
const MAX_SAMPLES: usize = 101;
const OUTLIER_TICK_NANOS: u64 = TICK_NANOS * 10;
const SHA256_HEX_BYTES: usize = 64;
const SECRET: &str = "private-token";
const HOST_PATH: &str = "/private/agent/checkout";
const IO_BYTES: usize = 1024 * 1024;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

#[test]
fn guest_io_sample_records_both_throughputs_and_guest_monotonic_times() {
    let sample = harness::guest_io_sample(harness::GuestIoTimes {
        write_start_ns: 10,
        write_end_ns: 20,
        read_start_ns: 30,
        read_end_ns: 50,
        bytes: IO_BYTES,
    })
    .expect("complete guest sample");
    assert_eq!(sample.write_start_ns, 10);
    assert_eq!(sample.write_end_ns, 20);
    assert_eq!(sample.read_start_ns, 30);
    assert_eq!(sample.read_end_ns, 50);
    assert_eq!(sample.bytes, IO_BYTES);
    assert_eq!(sample.write_bytes_per_second, IO_BYTES as u64 * NANOS_PER_SECOND / 10);
    assert_eq!(sample.read_bytes_per_second, IO_BYTES as u64 * NANOS_PER_SECOND / 20);
}

#[test]
fn guest_io_sample_rejects_incomplete_or_reversed_phase() {
    let cases = [
        harness::GuestIoTimes {
            write_start_ns: 1,
            write_end_ns: 1,
            read_start_ns: 2,
            read_end_ns: 3,
            bytes: IO_BYTES,
        },
        harness::GuestIoTimes {
            write_start_ns: 1,
            write_end_ns: 2,
            read_start_ns: 1,
            read_end_ns: 3,
            bytes: IO_BYTES,
        },
        harness::GuestIoTimes {
            write_start_ns: 1,
            write_end_ns: 2,
            read_start_ns: 2,
            read_end_ns: 2,
            bytes: IO_BYTES,
        },
        harness::GuestIoTimes {
            write_start_ns: 1,
            write_end_ns: 2,
            read_start_ns: 2,
            read_end_ns: 3,
            bytes: IO_BYTES - 1,
        },
    ];
    let valid = harness::guest_io_sample(harness::GuestIoTimes {
        write_start_ns: 1,
        write_end_ns: 2,
        read_start_ns: 2,
        read_end_ns: 3,
        bytes: IO_BYTES,
    })
    .expect("measured phases");
    let measured_phases = [valid.write_bytes_per_second, valid.read_bytes_per_second]
        .into_iter()
        .filter(|throughput| *throughput > 0)
        .count();
    assert!(measured_phases >= 2);
    assert!(cases.len() > measured_phases);
    for case in cases {
        assert!(matches!(harness::guest_io_sample(case), Err(MeasurementError::Invalid(_))));
    }
}

struct FakeClock {
    start: Instant,
    ticks: AtomicUsize,
    tick_nanos: u64,
}

impl FakeClock {
    fn new() -> Self {
        Self::with_tick(TICK_NANOS)
    }

    fn with_tick(tick_nanos: u64) -> Self {
        Self { start: Instant::now(), ticks: AtomicUsize::new(0), tick_nanos }
    }
}

impl MeasurementClock for FakeClock {
    fn now(&self) -> Instant {
        let tick = self.ticks.fetch_add(1, Ordering::SeqCst) as u64;
        self.start + Duration::from_nanos(tick * self.tick_nanos)
    }
}

struct FakeHost {
    refusal: Option<MicroVmRefusal>,
}

impl HostProbe for FakeHost {
    fn inspect(&self) -> MeasurementResult<HostFacts> {
        if let Some(reason) = self.refusal {
            return Err(MeasurementError::Refused(reason));
        }
        Ok(HostFacts {
            os: "Linux".to_owned(),
            architecture: "x86_64".to_owned(),
            cpu_model: "fixture cpu".to_owned(),
            kernel_version: "fixture kernel".to_owned(),
            ram_bytes: 16 * 1024 * 1024 * 1024,
            signing_mode: "not_applicable".to_owned(),
            scratch_filesystem: "ext4".to_owned(),
        })
    }
}

struct FakeSessionServices {
    clock: Arc<dyn MeasurementClock>,
    residue: bool,
    in_process_vm_active: bool,
    start_kind: Option<VmStartKind>,
}

impl SessionCycle for FakeSessionServices {
    fn in_process_vm_active(&self) -> MeasurementResult<bool> {
        Ok(self.in_process_vm_active)
    }

    fn in_cycle_snapshot(&self) -> MeasurementResult<Option<ResourceSnapshot>> {
        Ok(Some(ResourceSnapshot::default()))
    }

    fn run(&mut self) -> MeasurementFuture<'_, harness::CycleTimings> {
        Box::pin(async {
            let start = self.clock.now();
            let preflight = self.clock.now();
            let handshake = self.clock.now();
            let spawned = self.clock.now();
            let output = self.clock.now();
            let stopped = self.clock.now();
            let teardown = self.clock.now();
            if self.residue {
                return Err(MeasurementError::Residue(vec![TeardownResidue {
                    kind: ResidueKind::Mount,
                    identifier: HOST_PATH.to_owned(),
                }]));
            }
            Ok(harness::CycleTimings {
                preflight_ns: nanos(start, preflight),
                boot_to_handshake_ns: nanos(preflight, handshake),
                spawn_ns: nanos(start, spawned),
                first_output_ns: nanos(handshake, output),
                stop_ns: nanos(output, stopped),
                teardown_ns: nanos(stopped, teardown),
                first_output_bytes: 1,
                first_output_bytes_per_second: 1,
                guest_true_exit_code: 0,
                virtiofs: harness::GuestIoSample {
                    write_start_ns: 1,
                    write_end_ns: 2,
                    read_start_ns: 2,
                    read_end_ns: 3,
                    bytes: IO_BYTES,
                    write_bytes_per_second: IO_BYTES as u64 * NANOS_PER_SECOND,
                    read_bytes_per_second: IO_BYTES as u64 * NANOS_PER_SECOND,
                },
                boot_trace: None,
                restore_failure: None,
                start_kind: self.start_kind.clone(),
            })
        })
    }
}

fn nanos(start: Instant, end: Instant) -> u64 {
    end.duration_since(start).as_nanos() as u64
}

fn digests() -> ArtifactDigests {
    ArtifactDigests {
        manifest_sha256: "d".repeat(SHA256_HEX_BYTES),
        kernel_sha256: "a".repeat(SHA256_HEX_BYTES),
        rootfs_sha256: "b".repeat(SHA256_HEX_BYTES),
        sidecar_sha256: Some("c".repeat(SHA256_HEX_BYTES)),
        sizes: ArtifactSizes {
            manifest_bytes: 1,
            kernel_bytes: 2,
            rootfs_bytes: 3,
            sidecar_bytes: Some(4),
        },
    }
}

struct FakeResources {
    snapshots: std::sync::Mutex<std::collections::VecDeque<ResourceSnapshot>>,
}

impl ResourceProbe for FakeResources {
    fn snapshot(&self) -> MeasurementResult<ResourceSnapshot> {
        self.snapshots
            .lock()
            .map_err(|_| MeasurementError::Invalid("resource lock"))?
            .pop_front()
            .ok_or(MeasurementError::Invalid("missing resource snapshot"))
    }
}

#[test]
fn native_probe_finds_fixture_socket_and_scratch_entries() {
    let root = tempfile::tempdir().expect("temporary fixture");
    let runtime = root.path().join("runtime");
    let scratch = root.path().join("scratch");
    std::fs::create_dir(&runtime).expect("runtime");
    std::fs::create_dir(&scratch).expect("scratch");
    std::fs::create_dir(scratch.join("session")).expect("session scratch");
    std::fs::write(scratch.join("overlay.img"), b"fixture").expect("scratch file");
    let _socket =
        std::os::unix::net::UnixListener::bind(runtime.join("guest.sock")).expect("fixture socket");
    let probe = NativeResourceProbe {
        roots: Arc::new(std::sync::Mutex::new(vec![root.path().to_path_buf()])),
    };
    let snapshot = probe.snapshot().expect("resource snapshot");
    assert!(!snapshot.sockets.is_empty());
    assert!(snapshot.sockets.contains(&"0/runtime/guest.sock".to_owned()));
    assert!(!snapshot.scratch_dirs.is_empty());
    assert!(snapshot.scratch_dirs.contains(&"0/scratch/session".to_owned()));
    assert!(!snapshot.scratch_files.is_empty());
    assert!(snapshot.scratch_files.contains(&"0/scratch/overlay.img".to_owned()));
    assert!(snapshot.host_peak_rss_bytes > 0);
}

#[test]
fn native_probe_tracks_nested_empty_scratch_directory_added_after_snapshot() {
    let root = tempfile::tempdir().expect("temporary fixture");
    let session = root.path().join("scratch").join("session");
    std::fs::create_dir_all(&session).expect("session scratch");
    let probe = NativeResourceProbe {
        roots: Arc::new(std::sync::Mutex::new(vec![root.path().to_path_buf()])),
    };
    let before = probe.snapshot().expect("before snapshot");
    assert_eq!(before.scratch_dirs.len(), 1);
    assert!(before.scratch_dirs.contains(&"0/scratch/session".to_owned()));
    std::fs::create_dir(session.join("leak")).expect("empty nested scratch directory");
    let after = probe.snapshot().expect("after snapshot");
    assert_eq!(after.scratch_dirs.len(), before.scratch_dirs.len() + 1);
    assert!(after.scratch_dirs.contains(&"0/scratch/session/leak".to_owned()));
}

#[cfg(target_os = "linux")]
#[test]
fn native_probe_ignores_unrelated_vm_started_during_session() {
    let roots = vec![std::path::PathBuf::from("/bench/session")];
    let before = "41 /usr/bin/cloud-hypervisor --api-socket /bench/session/runtime/api.sock\n\
                  45 /usr/bin/virtiofsd --socket-path /bench/session/runtime/virtiofs.sock\n";
    let after = "41 /usr/bin/cloud-hypervisor --api-socket /bench/session/runtime/api.sock\n\
         42 /usr/bin/cloud-hypervisor --api-socket /other/runtime/api.sock\n\
         43 /usr/bin/virtiofsd --socket-path /other/runtime/virtiofs.sock\n\
         44 /usr/bin/cloud-hypervisor --api-socket /bench/session-other/runtime/api.sock\n\
         45 /usr/bin/virtiofsd --socket-path /bench/session/runtime/virtiofs.sock\n";
    assert!(after.lines().count() >= 5);
    let before_owned = harness::owned_process_pids(before, &roots).expect("before processes");
    let after_owned = harness::owned_process_pids(after, &roots).expect("after processes");
    assert!(!before_owned.0.is_empty());
    assert_eq!(after_owned, before_owned);
    assert_eq!(after_owned.0, vec![41]);
    assert_eq!(after_owned.1, vec![45]);
}

#[cfg(target_os = "linux")]
#[test]
fn native_probe_identifies_descriptor_launched_vm_and_sidecar() {
    let roots = vec![std::path::PathBuf::from("/bench/session")];
    let processes = "41 /proc/self/fd/7 --api-socket /bench/session/runtime/api.sock\n\
                     42 /proc/self/fd/8 --socket-path /bench/session/runtime/virtiofs.sock\n\
                     43 /proc/self/fd/9 --api-socket /bench/session-other/runtime/api.sock\n\
                     44 /proc/self/fd/10 --socket-path /bench/session-other/runtime/virtiofs.sock\n\
                     45 /usr/bin/sh --api-socket /bench/session/runtime/api.sock\n\
                     46 /proc/self/fd/11 --kernel /bench/session/runtime/api.sock\n";
    assert!(processes.lines().count() > roots.len());
    let owned = harness::owned_process_pids(processes, &roots).expect("owned processes");
    assert!(!owned.0.is_empty());
    assert!(!owned.1.is_empty());
    assert_eq!(owned.0, vec![41]);
    assert_eq!(owned.1, vec![42]);
}

#[test]
fn mount_probe_ignores_sibling_and_source_only_paths() {
    let roots = vec![std::path::PathBuf::from("/bench/session")];
    let before = "tmpfs on /bench/session/runtime type tmpfs (rw)\n\
                  devfs on /bench/session/scratch (devfs, local)\n";
    let after = "tmpfs on /bench/session/runtime type tmpfs (rw)\n\
                 devfs on /bench/session/scratch (devfs, local)\n\
                 tmpfs on /bench/session-other/runtime type tmpfs (rw)\n\
                 /bench/session/source on /other/target (apfs, local)\n";
    assert!(after.lines().count() > roots.len());
    let before_owned = harness::owned_mounts(before, &roots);
    let after_owned = harness::owned_mounts(after, &roots);
    assert!(!before_owned.is_empty());
    assert!(!after_owned.is_empty());
    assert_eq!(after_owned, before_owned);
    assert_eq!(after_owned, vec!["0/runtime".to_owned(), "0/scratch".to_owned()]);
}

#[tokio::test]
async fn resource_snapshots_and_first_output_sample_are_recorded() {
    let host = FakeHost { refusal: None };
    let before = ResourceSnapshot { host_peak_rss_bytes: 100, ..ResourceSnapshot::default() };
    let after = ResourceSnapshot { host_peak_rss_bytes: 200, ..ResourceSnapshot::default() };
    let probe =
        FakeResources { snapshots: std::sync::Mutex::new([before.clone(), after.clone()].into()) };
    let factory =
        |_: usize, clock: Arc<dyn MeasurementClock>| -> MeasurementResult<Box<dyn SessionCycle>> {
            Ok(Box::new(FakeSessionServices {
                clock,
                residue: false,
                in_process_vm_active: false,
                start_kind: None,
            }))
        };
    let record = measure_microvm(MeasurementSpec {
        cycles: 1,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: Some(&probe),
        cycle_factory: &factory,
    })
    .await
    .expect("measurement");
    assert!(!record.cycles.is_empty());
    assert_eq!(record.cycles[0].first_output_bytes, 1);
    assert_eq!(record.cycles[0].first_output_bytes_per_second, 1);
    assert_eq!(record.cycles[0].guest_true_exit_code, 0);
    assert_eq!(record.cycles[0].virtiofs.bytes, IO_BYTES);
    assert!(!record.resources.is_empty());
    assert_eq!(record.resources[0].before, before);
    assert!(record.resources[0].during.is_some());
    assert_eq!(record.resources[0].after, after);
}

#[tokio::test]
async fn default_live_cycles_record_cold_warm_spawn_teardown_and_residue() {
    let host = FakeHost { refusal: None };
    let snapshots =
        (0..harness::DEFAULT_LIVE_CYCLES * 2).map(|_| ResourceSnapshot::default()).collect();
    let probe = FakeResources { snapshots: std::sync::Mutex::new(snapshots) };
    let factory = |index: usize,
                   clock: Arc<dyn MeasurementClock>|
     -> MeasurementResult<Box<dyn SessionCycle>> {
        Ok(Box::new(FakeSessionServices {
            clock,
            residue: false,
            in_process_vm_active: false,
            start_kind: Some(if index == 0 { VmStartKind::ColdBoot } else { VmStartKind::Restore }),
        }))
    };
    let mut record = measure_microvm(MeasurementSpec {
        cycles: harness::DEFAULT_LIVE_CYCLES,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: Some(&probe),
        cycle_factory: &factory,
    })
    .await
    .expect("default measurement");
    for cycle in record.cycles.iter_mut().skip(1) {
        cycle.boot_trace = Some(agents::microvm::backend::BootTraceSnapshot {
            events: vec![agents::microvm::backend::BootTraceEvent {
                elapsed_ns: TICK_NANOS,
                kind: agents::microvm::backend::BootTraceKind::VzRestoreCompleted { failure: None },
            }],
            truncated: false,
        });
    }
    harness::require_warm_restores(&record, harness::DEFAULT_LIVE_CYCLES)
        .expect("warm restore record");
    assert_eq!(harness::DEFAULT_LIVE_CYCLES, 20);
    assert!(!record.cycles.is_empty());
    assert_eq!(record.repetitions, harness::DEFAULT_LIVE_CYCLES);
    assert_eq!(record.cycles.len(), record.repetitions);
    assert_eq!(record.resources.len(), record.repetitions);
    assert_eq!(record.spawn.samples, record.repetitions);
    assert_eq!(record.teardown.samples, record.repetitions);
    assert_eq!(record.cold_start.as_ref().expect("cold start").samples, 1);
    assert_eq!(record.warm_start.as_ref().expect("warm start").samples, DEFAULT_WARM_CYCLES);
    assert!(record.residue.is_empty());
    let json = serde_json::to_value(&record).expect("default measurement JSON");
    assert_eq!(json["cycles"].as_array().expect("cycle samples").len(), record.repetitions);
    assert_eq!(json["cycles"][0]["start_kind"], "cold_boot");
    assert_eq!(json["cycles"][1]["start_kind"], "restore");
    assert_eq!(json["spawn"]["samples"].as_u64(), Some(record.repetitions as u64));
    assert_eq!(json["teardown"]["samples"].as_u64(), Some(record.repetitions as u64));
    assert_eq!(json["residue"].as_array().expect("residue samples").len(), 0);
    record.cycles[1].boot_trace = None;
    assert!(matches!(
        harness::require_warm_restores(&record, harness::DEFAULT_LIVE_CYCLES),
        Err(MeasurementError::Invalid(_))
    ));

    let cold_factory = |index: usize,
                        clock: Arc<dyn MeasurementClock>|
     -> MeasurementResult<Box<dyn SessionCycle>> {
        Ok(Box::new(FakeSessionServices {
            clock,
            residue: false,
            in_process_vm_active: false,
            start_kind: Some(if index == 0 {
                VmStartKind::ColdBoot
            } else {
                VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
                    agents::microvm::backend::RestoreFailureReason::DispatchTimeout,
                ))
            }),
        }))
    };
    let mut cold_only = measure_microvm(MeasurementSpec {
        cycles: harness::DEFAULT_LIVE_CYCLES,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: None,
        cycle_factory: &cold_factory,
    })
    .await
    .expect("cold-only measurement");
    assert_eq!(cold_only.cycles.len(), harness::DEFAULT_LIVE_CYCLES);
    assert!(cold_only.warm_start.is_none());
    assert!(matches!(
        harness::require_warm_restores(&cold_only, harness::DEFAULT_LIVE_CYCLES),
        Err(MeasurementError::Invalid(_))
    ));
    let restore_failure = agents::microvm::backend::RestoreFailureReason::ResumeFailed;
    cold_only.cycles[1].restore_failure = Some(restore_failure.clone());
    cold_only.cycles[1].boot_trace = Some(agents::microvm::backend::BootTraceSnapshot {
        events: vec![agents::microvm::backend::BootTraceEvent {
            elapsed_ns: TICK_NANOS,
            kind: agents::microvm::backend::BootTraceKind::VzRestoreCompleted {
                failure: Some(restore_failure),
            },
        }],
        truncated: false,
    });
    let rejection = harness::require_warm_restores(&cold_only, harness::DEFAULT_LIVE_CYCLES)
        .expect_err("cold fallback must be rejected");
    let diagnostic = harness::rejected_measurement_record(&cold_only, &rejection);
    let json = serde_json::to_value(diagnostic).expect("rejected measurement JSON");
    assert_eq!(json["status"], "failed");
    assert_eq!(json["restore_failure"], "resume_failed");
    assert_eq!(
        json["measurement"]["cycles"].as_array().expect("cycles").len(),
        harness::DEFAULT_LIVE_CYCLES
    );
    assert_eq!(json["measurement"]["cycles"][1]["restore_failure"], "resume_failed");
    assert_eq!(
        json["measurement"]["cycles"][1]["boot_trace"]["events"][0]["kind"]["vz_restore_completed"]
            ["failure"],
        "resume_failed"
    );

    let failed_factory = |index: usize,
                          clock: Arc<dyn MeasurementClock>|
     -> MeasurementResult<Box<dyn SessionCycle>> {
        Ok(Box::new(FakeSessionServices {
            clock,
            residue: index == DEFAULT_WARM_CYCLES,
            in_process_vm_active: false,
            start_kind: Some(VmStartKind::Restore),
        }))
    };
    let failed = measure_microvm(MeasurementSpec {
        cycles: harness::DEFAULT_LIVE_CYCLES,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: None,
        cycle_factory: &failed_factory,
    })
    .await;
    assert!(matches!(failed, Err(MeasurementError::Residue(_))));
}

#[tokio::test]
async fn first_cycle_restore_is_warm_and_fails_cold_requirement() {
    let host = FakeHost { refusal: None };
    let factory =
        |_: usize, clock: Arc<dyn MeasurementClock>| -> MeasurementResult<Box<dyn SessionCycle>> {
            Ok(Box::new(FakeSessionServices {
                clock,
                residue: false,
                in_process_vm_active: false,
                start_kind: Some(VmStartKind::Restore),
            }))
        };
    let mut record = measure_microvm(MeasurementSpec {
        cycles: harness::DEFAULT_LIVE_CYCLES,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: None,
        cycle_factory: &factory,
    })
    .await
    .expect("first restore measurement");
    assert_eq!(record.cycles.len(), harness::DEFAULT_LIVE_CYCLES);
    assert_eq!(record.first_cycle_start_ns, TICK_NANOS * 2);
    assert!(record.cold_start.is_none());
    assert_eq!(record.warm_start.as_ref().expect("restore timing").samples, record.cycles.len());
    let json = serde_json::to_value(&record).expect("first restore measurement JSON");
    assert_eq!(json["cycles"][0]["start_kind"], "restore");
    assert!(json["cold_start"].is_null());
    assert_eq!(json["warm_start"]["samples"].as_u64(), Some(record.cycles.len() as u64));
    for cycle in record.cycles.iter_mut().skip(1) {
        cycle.boot_trace = Some(agents::microvm::backend::BootTraceSnapshot {
            events: vec![agents::microvm::backend::BootTraceEvent {
                elapsed_ns: TICK_NANOS,
                kind: agents::microvm::backend::BootTraceKind::VzRestoreCompleted { failure: None },
            }],
            truncated: false,
        });
    }
    let rejection = harness::require_warm_restores(&record, harness::DEFAULT_LIVE_CYCLES)
        .expect_err("missing cold start must fail");
    assert!(matches!(
        rejection,
        MeasurementError::Invalid(
            "one cold boot or cold fallback and subsequent warm restore cycles required"
        )
    ));
}

#[tokio::test]
async fn first_cycle_cold_fallback_meets_cold_requirement() {
    let host = FakeHost { refusal: None };
    let factory = |index: usize,
                   clock: Arc<dyn MeasurementClock>|
     -> MeasurementResult<Box<dyn SessionCycle>> {
        Ok(Box::new(FakeSessionServices {
            clock,
            residue: false,
            in_process_vm_active: false,
            start_kind: Some(if index == 0 {
                VmStartKind::ColdBootFallback(SnapshotFallbackReason::CaptureFailed)
            } else {
                VmStartKind::Restore
            }),
        }))
    };
    let mut record = measure_microvm(MeasurementSpec {
        cycles: harness::DEFAULT_LIVE_CYCLES,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: None,
        cycle_factory: &factory,
    })
    .await
    .expect("fallback first measurement");
    assert_eq!(record.cycles.len(), harness::DEFAULT_LIVE_CYCLES);
    assert_eq!(record.cold_start.as_ref().expect("fallback timing").samples, 1);
    assert_eq!(record.warm_start.as_ref().expect("restore timing").samples, DEFAULT_WARM_CYCLES);
    let json = serde_json::to_value(&record).expect("fallback first measurement JSON");
    assert_eq!(json["cycles"][0]["start_kind"]["cold_boot_fallback"], "capture_failed");
    assert_eq!(json["cycles"][1]["start_kind"], "restore");
    for cycle in record.cycles.iter_mut().skip(1) {
        cycle.boot_trace = Some(agents::microvm::backend::BootTraceSnapshot {
            events: vec![agents::microvm::backend::BootTraceEvent {
                elapsed_ns: TICK_NANOS,
                kind: agents::microvm::backend::BootTraceKind::VzRestoreCompleted { failure: None },
            }],
            truncated: false,
        });
    }
    harness::require_warm_restores(&record, harness::DEFAULT_LIVE_CYCLES)
        .expect("first cold fallback and subsequent restores");
}

#[test]
fn restore_failure_reason_is_typed_in_trace_and_record_projection() {
    use agents::microvm::backend::{
        BootTraceEvent, BootTraceKind, BootTraceSnapshot, RestoreFailureReason,
    };
    use shared_errors::VzErrorDomain;

    let reason = RestoreFailureReason::Framework { domain: VzErrorDomain::Virtualization, code: 2 };
    let failed = BootTraceSnapshot {
        events: vec![BootTraceEvent {
            elapsed_ns: 7,
            kind: BootTraceKind::VzRestoreCompleted { failure: Some(reason.clone()) },
        }],
        truncated: false,
    };
    assert_eq!(harness::restore_failure_from_trace(&failed), Some(reason));
    let json = serde_json::to_value(&failed).expect("restore failure JSON");
    assert_eq!(
        json["events"][0]["kind"]["vz_restore_completed"]["failure"]["framework"]["code"],
        2
    );
    let restored = BootTraceSnapshot {
        events: vec![BootTraceEvent {
            elapsed_ns: 7,
            kind: BootTraceKind::VzRestoreCompleted { failure: None },
        }],
        truncated: false,
    };
    assert_eq!(harness::restore_failure_from_trace(&restored), None);
    assert!(serde_json::to_value(&restored).expect("restore success JSON")["events"][0]
        ["kind"]["vz_restore_completed"]["failure"]
        .is_null());
    for (reason, expected) in [
        (RestoreFailureReason::ShareBindingFailed, "share_binding_failed"),
        (RestoreFailureReason::ResumeFailed, "resume_failed"),
    ] {
        let post_callback_failed = BootTraceSnapshot {
            events: vec![
                BootTraceEvent {
                    elapsed_ns: 7,
                    kind: BootTraceKind::VzRestoreCompleted { failure: None },
                },
                BootTraceEvent {
                    elapsed_ns: 8,
                    kind: BootTraceKind::VzRestoreCompleted { failure: Some(reason.clone()) },
                },
            ],
            truncated: false,
        };
        assert_eq!(harness::restore_failure_from_trace(&post_callback_failed), Some(reason));
        let failure =
            MeasurementError::Invalid("restore failed").with_boot_trace(post_callback_failed);
        let record = harness::failed_measurement_record(&failure).expect("failed cycle record");
        let json = serde_json::to_value(record).expect("failed cycle JSON");
        assert_eq!(json["status"], "failed");
        assert_eq!(json["restore_failure"], expected);
        assert_eq!(json["boot_trace"]["events"].as_array().expect("events").len(), 2);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn restore_callback_and_receive_failures_reach_record_projection() {
    use agents::microvm::backend::{
        RestoreFailureReason, macos_failed_boot_trace_round_trip_for_test,
        macos_restore_completion_for_test, macos_take_failed_boot_trace_for_test,
    };
    use shared_errors::{MicroVmSessionId, VzErrorDomain};

    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/microvm/macos.rs"));
    assert!(source.contains("send_restore_callback_result(error, &tx);"));
    let restore = source
        .split_once("fn restore(&self, path: &Path, plan: &DevicePlan)")
        .expect("restore production path")
        .1
        .split_once("fn save_template(")
        .expect("restore production boundary")
        .0;
    assert!(restore.contains("receive_restore_completion("));
    assert!(restore.contains("RestoreFailureReason::StateFileIo"));
    assert!(restore.contains("RestoreFailureReason::ShareBindingFailed"));
    assert!(restore.contains("RestoreFailureReason::ResumeFailed"));
    assert!(restore.contains("recoverable_restore_failure("));
    assert!(
        restore
            .find("if let Err(error) = self.set_session_share(plan)")
            .expect("session share binding")
            < restore.find("self.operate(VmOperation::Resume)").expect("guest resume")
    );
    let start = source
        .split_once("fn start_with_mode(")
        .expect("start production path")
        .1
        .split_once("fn build(")
        .expect("start production boundary")
        .0;
    assert!(start.contains("record_failed_boot_trace(&boot_trace)?;"));

    let id = MicroVmSessionId::try_from("measurement-restore".to_owned()).expect("session id");
    let scenarios = [
        None,
        Some(RestoreFailureReason::Framework { domain: VzErrorDomain::Virtualization, code: 2 }),
        Some(RestoreFailureReason::DispatchTimeout),
        Some(RestoreFailureReason::DispatchDisconnected),
        Some(RestoreFailureReason::CallbackTimeout),
        Some(RestoreFailureReason::CallbackDisconnected),
        Some(RestoreFailureReason::StateFileIo),
        Some(RestoreFailureReason::ShareBindingFailed),
        Some(RestoreFailureReason::ResumeFailed),
    ];
    let mut succeeded = 0;
    let mut failed = 0;
    for expected in scenarios.iter().cloned() {
        let (actual, trace) = macos_restore_completion_for_test(&id, expected.clone())
            .expect("restore callback result");
        if expected == Some(RestoreFailureReason::ShareBindingFailed) {
            assert!(matches!(
                actual,
                Err(shared_errors::Error::MicroVmFailed {
                    stage: shared_errors::MicroVmStage::Mount,
                    ..
                })
            ));
            failed += 1;
        } else if matches!(
            &expected,
            None | Some(RestoreFailureReason::Framework { .. })
                | Some(RestoreFailureReason::StateFileIo | RestoreFailureReason::ResumeFailed)
        ) {
            assert_eq!(actual.expect("known restore completion"), expected);
            succeeded += 1;
        } else {
            assert!(matches!(
                actual,
                Err(shared_errors::Error::MicroVmFailed {
                    stage: shared_errors::MicroVmStage::Boot,
                    ..
                })
            ));
            failed += 1;
        }
        assert_eq!(harness::restore_failure_from_trace(&trace), expected);
        let post_callback_failure = expected == Some(RestoreFailureReason::ShareBindingFailed);
        assert_eq!(trace.events.len(), if post_callback_failure { 2 } else { 1 });
        if post_callback_failure {
            assert!(matches!(
                &trace.events[0].kind,
                agents::microvm::backend::BootTraceKind::VzRestoreCompleted { failure: None }
            ));
        }
        assert!(matches!(
            trace.events.last().map(|event| &event.kind),
            Some(agents::microvm::backend::BootTraceKind::VzRestoreCompleted { failure })
                if failure == &expected
        ));
        if let Some(reason) = expected {
            let failure = MeasurementError::Invalid("restore failed").with_boot_trace(trace);
            let record = harness::failed_measurement_record(&failure).expect("failed record");
            let json = serde_json::to_value(record).expect("failed record JSON");
            assert_eq!(
                json["restore_failure"],
                serde_json::to_value(reason).expect("typed restore reason")
            );
        }
    }
    assert_eq!((succeeded, failed), (4, 5));
    let trace =
        macos_failed_boot_trace_round_trip_for_test(&id, RestoreFailureReason::CallbackTimeout)
            .expect("failed boot trace handoff");
    assert_eq!(
        harness::restore_failure_from_trace(&trace),
        Some(RestoreFailureReason::CallbackTimeout)
    );
    assert!(macos_take_failed_boot_trace_for_test().expect("trace consumed").is_none());
}

#[tokio::test]
async fn new_resource_after_teardown_rejects_record() {
    let host = FakeHost { refusal: None };
    let factory =
        |_: usize, clock: Arc<dyn MeasurementClock>| -> MeasurementResult<Box<dyn SessionCycle>> {
            Ok(Box::new(FakeSessionServices {
                clock,
                residue: false,
                in_process_vm_active: false,
                start_kind: None,
            }))
        };
    let scenarios = [
        ResourceSnapshot { vmm_pids: vec![42], ..ResourceSnapshot::default() },
        ResourceSnapshot { virtiofsd_pids: vec![43], ..ResourceSnapshot::default() },
        ResourceSnapshot { mounts: vec!["0/mount".to_owned()], ..ResourceSnapshot::default() },
        ResourceSnapshot {
            sockets: vec!["0/runtime/guest.sock".to_owned()],
            ..ResourceSnapshot::default()
        },
        ResourceSnapshot {
            scratch_dirs: vec!["0/scratch/session".to_owned()],
            ..ResourceSnapshot::default()
        },
        ResourceSnapshot {
            scratch_files: vec!["0/scratch/overlay.img".to_owned()],
            ..ResourceSnapshot::default()
        },
    ];
    assert!(!scenarios.is_empty());
    for after in scenarios {
        let probe = FakeResources {
            snapshots: std::sync::Mutex::new([ResourceSnapshot::default(), after].into()),
        };
        let result = measure_microvm(MeasurementSpec {
            cycles: 1,
            host: &host,
            clock: Arc::new(FakeClock::new()),
            digests: digests(),
            resource_probe: Some(&probe),
            cycle_factory: &factory,
        })
        .await;
        assert!(matches!(
            result,
            Err(MeasurementError::Invalid("host resources remain after teardown"))
        ));
    }
}

#[tokio::test]
async fn in_process_vm_left_active_rejects_record_with_unchanged_host_pid() {
    let host = FakeHost { refusal: None };
    let host_pid = std::process::id();
    let unchanged = ResourceSnapshot { vmm_pids: vec![host_pid], ..ResourceSnapshot::default() };
    let probe =
        FakeResources { snapshots: std::sync::Mutex::new([unchanged.clone(), unchanged].into()) };
    let factory =
        |_: usize, clock: Arc<dyn MeasurementClock>| -> MeasurementResult<Box<dyn SessionCycle>> {
            Ok(Box::new(FakeSessionServices {
                clock,
                residue: false,
                in_process_vm_active: true,
                start_kind: None,
            }))
        };
    let result = measure_microvm(MeasurementSpec {
        cycles: 1,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: Some(&probe),
        cycle_factory: &factory,
    })
    .await;
    assert!(matches!(
        result,
        Err(MeasurementError::Invalid("host resources remain after teardown"))
    ));
}

#[tokio::test]
async fn positive_cycles_are_recorded_with_injected_clock() {
    let host = FakeHost { refusal: None };
    let factory = |index: usize,
                   clock: Arc<dyn MeasurementClock>|
     -> MeasurementResult<Box<dyn SessionCycle>> {
        let start_kind = match index {
            0 => VmStartKind::ColdBoot,
            1 => VmStartKind::ColdBootFallback(SnapshotFallbackReason::CaptureFailed),
            _ => VmStartKind::Restore,
        };
        Ok(Box::new(FakeSessionServices {
            clock,
            residue: false,
            in_process_vm_active: false,
            start_kind: Some(start_kind),
        }))
    };
    let record = measure_microvm(MeasurementSpec {
        cycles: CYCLES,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: None,
        cycle_factory: &factory,
    })
    .await
    .expect("measurement");
    assert!(!record.cycles.is_empty());
    assert_eq!(record.cycles.len(), CYCLES);
    assert_eq!(record.repetitions, CYCLES);
    assert_eq!(record.first_cycle_start_ns, TICK_NANOS * 2);
    assert_eq!(record.first_cycle_label, "first in-process cycle");
    let warm = record.subsequent_start.as_ref().expect("warm summary");
    assert!(warm.samples > 0);
    assert_eq!(warm.samples, CYCLES - 1);
    assert_eq!(warm.p50_ns, TICK_NANOS * 2);
    assert_eq!(warm.p95_ns, TICK_NANOS * 2);
    assert_eq!(warm.max_ns, TICK_NANOS * 2);
    assert_eq!(record.spawn.samples, CYCLES);
    assert_eq!(record.spawn.p50_ns, TICK_NANOS * 3);
    assert_eq!(record.spawn.p95_ns, TICK_NANOS * 3);
    assert_eq!(record.spawn.max_ns, TICK_NANOS * 3);
    assert_eq!(record.cold_start.as_ref().expect("cold summary").samples, 2);
    assert_eq!(record.warm_start.as_ref().expect("restore summary").samples, 1);
    assert_eq!(record.teardown.samples, CYCLES);
    assert_eq!(record.teardown.p50_ns, TICK_NANOS * 2);
    assert_eq!(record.teardown.p95_ns, TICK_NANOS * 2);
    assert_eq!(record.teardown.max_ns, TICK_NANOS * 2);
    assert!(record.cold_definition.contains("cold fallback"));
    assert!(record.warm_definition.contains("successful VM restore"));
    assert_eq!(record.host.ram_bytes, 16 * 1024 * 1024 * 1024);
    assert_eq!(record.host.signing_mode, "not_applicable");
    assert_eq!(record.host.scratch_filesystem, "ext4");
    assert_eq!(record.digests.sizes.manifest_bytes, 1);
    assert_eq!(record.digests.sizes.kernel_bytes, 2);
    assert_eq!(record.digests.sizes.rootfs_bytes, 3);
    let json = serde_json::to_value(&record).expect("measurement JSON");
    assert_eq!(json["repetitions"].as_u64(), Some(CYCLES as u64));
    assert_eq!(json["cold_start"]["samples"].as_u64(), Some(2));
    assert_eq!(json["warm_start"]["samples"].as_u64(), Some(1));
    assert_eq!(json["spawn"]["max_ns"].as_u64(), Some(TICK_NANOS * 3));
    assert_eq!(json["cycles"][0]["spawn_ns"].as_u64(), Some(TICK_NANOS * 3));
    assert!(json["warm_start"].get("p99_ns").is_none());
    assert_eq!(json["teardown"]["max_ns"].as_u64(), Some(TICK_NANOS * 2));
    assert_eq!(json["host"]["ram_bytes"].as_u64(), Some(16 * 1024 * 1024 * 1024));
    assert_eq!(json["digests"]["sizes"]["rootfs_bytes"].as_u64(), Some(3));
    assert_eq!(
        json["digests"]["manifest_sha256"].as_str(),
        Some("d".repeat(SHA256_HEX_BYTES).as_str())
    );
    for cycle in record.cycles {
        assert_eq!(cycle.preflight_ns, TICK_NANOS);
        assert_eq!(cycle.boot_to_handshake_ns, TICK_NANOS);
        assert_eq!(cycle.spawn_ns, TICK_NANOS * 3);
        assert_eq!(cycle.first_output_ns, TICK_NANOS * 2);
        assert_eq!(cycle.stop_ns, TICK_NANOS);
        assert_eq!(cycle.teardown_ns, TICK_NANOS);
    }
}

#[tokio::test]
async fn start_and_spawn_summaries_report_the_observed_maximum() {
    let host = FakeHost { refusal: None };
    let factory =
        |index: usize, _: Arc<dyn MeasurementClock>| -> MeasurementResult<Box<dyn SessionCycle>> {
            let tick = if index == MAX_SAMPLES - 1 { OUTLIER_TICK_NANOS } else { TICK_NANOS };
            Ok(Box::new(FakeSessionServices {
                clock: Arc::new(FakeClock::with_tick(tick)),
                residue: false,
                in_process_vm_active: false,
                start_kind: Some(VmStartKind::ColdBoot),
            }))
        };
    let record = measure_microvm(MeasurementSpec {
        cycles: MAX_SAMPLES,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: None,
        cycle_factory: &factory,
    })
    .await
    .expect("measurement");
    assert_eq!(record.cycles.len(), MAX_SAMPLES);
    assert_eq!(record.cold_start.as_ref().expect("cold summary").samples, MAX_SAMPLES);
    assert_eq!(record.cold_start.as_ref().expect("cold summary").p95_ns, TICK_NANOS * 2);
    assert_eq!(record.cold_start.as_ref().expect("cold summary").max_ns, OUTLIER_TICK_NANOS * 2);
    assert_eq!(record.spawn.p95_ns, TICK_NANOS * 3);
    assert_eq!(record.spawn.max_ns, OUTLIER_TICK_NANOS * 3);
}

#[tokio::test]
async fn residue_rejects_the_entire_measurement() {
    let host = FakeHost { refusal: None };
    let factory =
        |_: usize, clock: Arc<dyn MeasurementClock>| -> MeasurementResult<Box<dyn SessionCycle>> {
            Ok(Box::new(FakeSessionServices {
                clock,
                residue: true,
                in_process_vm_active: false,
                start_kind: None,
            }))
        };
    let result = measure_microvm(MeasurementSpec {
        cycles: CYCLES,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: None,
        cycle_factory: &factory,
    })
    .await;
    assert!(matches!(result, Err(MeasurementError::Residue(items)) if items.len() == 1));
}

#[tokio::test]
async fn missing_hypervisor_refuses_before_cycle_factory() {
    let host = FakeHost { refusal: Some(MicroVmRefusal::MissingKvm) };
    let calls = AtomicUsize::new(0);
    let factory =
        |_: usize, clock: Arc<dyn MeasurementClock>| -> MeasurementResult<Box<dyn SessionCycle>> {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(FakeSessionServices {
                clock,
                residue: false,
                in_process_vm_active: false,
                start_kind: None,
            }))
        };
    let result = measure_microvm(MeasurementSpec {
        cycles: CYCLES,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: None,
        cycle_factory: &factory,
    })
    .await;
    assert!(matches!(result, Err(MeasurementError::Refused(MicroVmRefusal::MissingKvm))));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn serialized_record_contains_digests_without_secret_or_host_path() {
    let host = FakeHost { refusal: None };
    let factory =
        |_: usize, clock: Arc<dyn MeasurementClock>| -> MeasurementResult<Box<dyn SessionCycle>> {
            Ok(Box::new(FakeSessionServices {
                clock,
                residue: false,
                in_process_vm_active: false,
                start_kind: None,
            }))
        };
    let record = measure_microvm(MeasurementSpec {
        cycles: 1,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: None,
        cycle_factory: &factory,
    })
    .await
    .expect("measurement");
    assert!(!record.cycles.is_empty());
    let json = serde_json::to_string(&record).expect("serialize");
    assert!(json.contains(&"a".repeat(SHA256_HEX_BYTES)));
    assert!(json.contains("\"virtiofs\""));
    assert!(json.contains("\"guest_true_exit_code\""));
    assert!(!json.contains(SECRET));
    assert!(!json.contains(HOST_PATH));
    assert!(!json.contains("/"));
}

#[tokio::test]
async fn zero_cycles_are_refused() {
    let host = FakeHost { refusal: None };
    let factory =
        |_: usize, clock: Arc<dyn MeasurementClock>| -> MeasurementResult<Box<dyn SessionCycle>> {
            Ok(Box::new(FakeSessionServices {
                clock,
                residue: false,
                in_process_vm_active: false,
                start_kind: None,
            }))
        };
    let result = measure_microvm(MeasurementSpec {
        cycles: 0,
        host: &host,
        clock: Arc::new(FakeClock::new()),
        digests: digests(),
        resource_probe: None,
        cycle_factory: &factory,
    })
    .await;
    assert!(matches!(result, Err(MeasurementError::Invalid(_))));
}

#[test]
fn measurement_error_reports_payloads() {
    let refused = MeasurementError::Refused(MicroVmRefusal::MissingKvm);
    assert!(refused.to_string().contains("KVM unavailable"));
    let session = MeasurementError::Session(Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::MissingKvm,
    });
    assert!(session.to_string().contains("KVM unavailable"));
    let invalid = MeasurementError::Invalid("invalid fixture");
    assert!(invalid.to_string().contains("invalid fixture"));
    let guest_exit = MeasurementError::GuestExit { command: "/bin/true", code: 7 };
    assert!(guest_exit.to_string().contains("/bin/true exited with code 7"));
    let residue = MeasurementError::Residue(vec![TeardownResidue {
        kind: ResidueKind::Mount,
        identifier: HOST_PATH.to_owned(),
    }]);
    assert!(residue.to_string().contains(HOST_PATH));
}
