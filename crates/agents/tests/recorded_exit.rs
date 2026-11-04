use agents::{AgentRunFuture, MicroVmBackendHandle, RunHandle, RunnerExitEvidence, RunnerLiveness};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::agent_runtime::{AgentRunId, IsolationClass, RunAttempt};
use shared_types::microvm::{GuestExit, ScratchUsage, SessionEvent, TeardownReport};
use tokio::sync::{mpsc, watch};

const RUN_ID_BYTE: u8 = 0x78;
const RUN_ATTEMPT: u64 = 1;
const SUCCESS_EXIT_CODE: i32 = 0;
const FAILURE_EXIT_CODE: i32 = 1;

struct TearingDownGuest {
    run_id: AgentRunId,
    status: watch::Sender<RunnerLiveness>,
    recorded: Option<GuestExit>,
    vm_alive: bool,
}

impl MicroVmBackendHandle for TearingDownGuest {
    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        let vm_alive = self.vm_alive;
        Box::pin(async move { Ok(vm_alive) })
    }

    fn recorded_exit(&self) -> Result<Option<GuestExit>> {
        Ok(self.recorded.clone())
    }

    fn session_id(&self) -> MicroVmSessionId {
        MicroVmSessionId::try_from(self.run_id.to_hex()).expect("session id")
    }

    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.status.subscribe()
    }

    fn take_events(&self) -> Result<mpsc::Receiver<SessionEvent>> {
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    }

    fn cancel(&self) {}

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        let session_id = self.session_id();
        Box::pin(async move {
            Ok(TeardownReport {
                session_id,
                scratch_usage: ScratchUsage::NotMeasured,
                guest_stopped: true,
                sidecars_reaped: true,
                mounts_released: true,
                overlay_removed: true,
                residue: Vec::new(),
            })
        })
    }
}

async fn inspect_during_teardown(recorded: Option<GuestExit>, vm_alive: bool) -> RunnerLiveness {
    let run_id = AgentRunId::from_bytes([RUN_ID_BYTE; 16]);
    let (status, _) = watch::channel(RunnerLiveness::Alive);
    let guest = TearingDownGuest { run_id, status, recorded, vm_alive };
    let handle = RunHandle::micro_vm(run_id, RunAttempt::new(RUN_ATTEMPT), Box::new(guest))
        .expect("run handle");
    handle.inspect_micro_vm().await.expect("inspection")
}

#[tokio::test]
async fn recorded_exit_zero_during_teardown_reports_the_guest_exit() {
    let liveness =
        inspect_during_teardown(Some(GuestExit::Code { code: SUCCESS_EXIT_CODE }), false).await;
    assert_eq!(
        liveness,
        RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
            code: SUCCESS_EXIT_CODE
        }))
    );
}

#[tokio::test]
async fn recorded_exit_wins_over_a_vm_that_still_answers_probes() {
    let liveness =
        inspect_during_teardown(Some(GuestExit::Code { code: SUCCESS_EXIT_CODE }), true).await;
    assert_eq!(
        liveness,
        RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
            code: SUCCESS_EXIT_CODE
        }))
    );
}

#[tokio::test]
async fn recorded_failing_exit_keeps_its_code() {
    let liveness =
        inspect_during_teardown(Some(GuestExit::Code { code: FAILURE_EXIT_CODE }), false).await;
    assert_eq!(
        liveness,
        RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
            code: FAILURE_EXIT_CODE
        }))
    );
}

#[tokio::test]
async fn recorded_lost_exit_stays_unknown() {
    assert_eq!(
        inspect_during_teardown(Some(GuestExit::Lost), false).await,
        RunnerLiveness::Unknown
    );
}

#[tokio::test]
async fn unrecorded_exit_follows_the_probe() {
    assert_eq!(inspect_during_teardown(None, false).await, RunnerLiveness::Unknown);
    assert_eq!(inspect_during_teardown(None, true).await, RunnerLiveness::Alive);
}
