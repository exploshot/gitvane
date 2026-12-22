use super::measurement_harness as harness;
use agents::microvm::backend::VmStartKind;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use harness::{
    ArtifactDigests, ArtifactSizes, HostFacts, HostProbe, MeasurementClock, MeasurementError,
    MeasurementFuture, MeasurementResult, MeasurementSpec, ResourceSnapshot, SessionCycle,
    measure_microvm,
};

const TICK_NANOS: u64 = 7;
const SHA256_HEX_BYTES: usize = 64;
const IO_BYTES: usize = 1024 * 1024;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

struct FakeClock {
    start: Instant,
    ticks: AtomicUsize,
}

impl MeasurementClock for FakeClock {
    fn now(&self) -> Instant {
        let tick = self.ticks.fetch_add(1, Ordering::SeqCst) as u64;
        self.start + Duration::from_nanos(tick * TICK_NANOS)
    }
}

struct FakeHost;

impl HostProbe for FakeHost {
    fn inspect(&self) -> MeasurementResult<HostFacts> {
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
}

impl SessionCycle for FakeSessionServices {
    fn in_process_vm_active(&self) -> MeasurementResult<bool> {
        Ok(false)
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
                start_kind: Some(VmStartKind::Restore),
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

#[tokio::test]
async fn first_cycle_restore_is_warm_and_fails_cold_requirement() {
    let factory =
        |_: usize, clock: Arc<dyn MeasurementClock>| -> MeasurementResult<Box<dyn SessionCycle>> {
            Ok(Box::new(FakeSessionServices { clock }))
        };
    let record = measure_microvm(MeasurementSpec {
        cycles: harness::DEFAULT_LIVE_CYCLES,
        host: &FakeHost,
        clock: Arc::new(FakeClock { start: Instant::now(), ticks: AtomicUsize::new(0) }),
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
    let rejection = harness::require_warm_restores(&record, harness::DEFAULT_LIVE_CYCLES)
        .expect_err("missing cold start must fail");
    assert!(matches!(
        rejection,
        MeasurementError::Invalid(
            "one cold boot or cold fallback and subsequent warm restore cycles required"
        )
    ));
    let diagnostic = harness::rejected_measurement_record(&record, &rejection);
    let json = serde_json::to_value(diagnostic).expect("rejected measurement JSON");
    assert_eq!(json["status"], "failed");
}
