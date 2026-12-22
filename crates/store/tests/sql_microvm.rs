use std::future::Future;

use shared_errors::microvm::ResidueKind;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, TeardownResidue};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::microvm::{GuestArchitecture, MicroVmState, SessionDescription};
use store::{AgentRunRecord, NewMicroVmRecord, SqlStore, open_app_sql_store};
use tokio::runtime::Runtime;

use crate::sql_support::scratch;

const GUEST_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SIDECAR_DIGEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct Fixture {
    runtime: Runtime,
    store: SqlStore,
    _directory: tempfile::TempDir,
}

impl Fixture {
    fn open() -> Self {
        let directory = scratch();
        let store = open_app_sql_store(directory.path()).expect("store");
        let runtime =
            tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        Self { runtime, store, _directory: directory }
    }

    fn run<T>(&self, future: impl Future<Output = T>) -> T {
        self.runtime.block_on(future)
    }

    fn record(&self, seed: u8) -> NewMicroVmRecord {
        let run = agent_run(seed);
        self.run(self.store.insert_agent_run(run.clone())).expect("agent run inserted");
        new_record(&run, seed)
    }

    fn unsettled(&self) -> Vec<store::MicroVmRecord> {
        self.run(self.store.list_unsettled_microvms()).expect("list unsettled")
    }
}

fn agent_run(seed: u8) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([seed; 16]),
            run_group_id: RunGroupId::new("microvm-tests".to_owned()).expect("run group"),
            repository_id: "repository:microvm".to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: format!("microvm-{seed}"),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

fn new_record(run: &AgentRunRecord, seed: u8) -> NewMicroVmRecord {
    NewMicroVmRecord {
        session: SessionDescription::new(
            run.run.run_id,
            IsolationClass::MicroVm,
            GuestArchitecture::X86_64,
            GUEST_DIGEST.to_owned(),
        )
        .expect("session description"),
        run_fence: u64::from(seed),
        sidecar_digest: Some(SIDECAR_DIGEST.to_owned()),
        process_identity: format!("process-{seed}"),
        scratch_path: format!("/scratch/{seed}"),
        worktree_identity: format!("worktree-{seed}"),
        user_layer: None,
    }
}

fn transition(fx: &Fixture, new: &NewMicroVmRecord, steps: &[(MicroVmState, MicroVmState)]) {
    for (expected, next) in steps {
        fx.run(fx.store.transition_microvm_state(new.session.session_id.clone(), *expected, *next))
            .expect("transition");
    }
}

fn residue_of(kind: ResidueKind, identifier: &str) -> TeardownResidue {
    TeardownResidue { kind, identifier: identifier.to_owned() }
}

#[test]
fn round_trip_preserves_session_fields_and_residue() {
    let fx = Fixture::open();
    let new = fx.record(1);
    fx.run(fx.store.record_microvm_preparing(new.clone())).expect("record preparing");
    let residue = residue_of(ResidueKind::Overlay, "overlay-1");
    fx.run(fx.store.record_microvm_residue(new.session.session_id.clone(), vec![residue.clone()]))
        .expect("record residue");
    let rows = fx.unsettled();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session, new.session);
    assert_eq!(rows[0].run_fence, new.run_fence);
    assert_eq!(rows[0].sidecar_digest, new.sidecar_digest);
    assert_eq!(rows[0].process_identity, new.process_identity);
    assert_eq!(rows[0].scratch_path, new.scratch_path);
    assert_eq!(rows[0].worktree_identity, new.worktree_identity);
    assert_eq!(rows[0].residue, vec![residue]);
    assert!(rows[0].updated_at_ms >= rows[0].created_at_ms);
}

#[test]
fn state_transition_uses_compare_and_swap_and_refuses_stale_state() {
    let fx = Fixture::open();
    let new = fx.record(2);
    fx.run(fx.store.record_microvm_preparing(new.clone())).expect("record preparing");
    let step = [(MicroVmState::Preparing, MicroVmState::Booting)];
    transition(&fx, &new, &step);
    let stale = fx.run(fx.store.transition_microvm_state(
        new.session.session_id.clone(),
        MicroVmState::Preparing,
        MicroVmState::Booting,
    ));
    assert!(matches!(
        stale,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Reconcile,
            reason: MicroVmRefusal::StaleFence
        })
    ));
    let rows = fx.unsettled();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session.state, MicroVmState::Booting);
}

#[test]
fn reopen_preserves_unsettled_session_and_residue() {
    let directory = scratch();
    let (new, residue) = {
        let store = open_app_sql_store(directory.path()).expect("store");
        let runtime = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
        let run = agent_run(3);
        runtime.block_on(store.insert_agent_run(run.clone())).expect("run");
        let new = new_record(&run, 3);
        runtime.block_on(store.record_microvm_preparing(new.clone())).expect("record preparing");
        let residue = residue_of(ResidueKind::Socket, "socket-3");
        runtime
            .block_on(
                store.record_microvm_residue(new.session.session_id.clone(), vec![residue.clone()]),
            )
            .expect("record residue");
        (new, residue)
    };
    let reopened = open_app_sql_store(directory.path()).expect("reopen");
    let runtime = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
    let rows = runtime.block_on(reopened.list_unsettled_microvms()).expect("list after reopen");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session.session_id, new.session.session_id);
    assert_eq!(rows[0].residue, vec![residue]);
}

#[test]
fn residue_blocks_settlement_until_reconciliation_clears_it() {
    let fx = Fixture::open();
    let new = fx.record(9);
    let id = new.session.session_id.clone();
    fx.run(fx.store.record_microvm_preparing(new.clone())).expect("record preparing");
    fx.run(
        fx.store.record_microvm_residue(
            id.clone(),
            vec![residue_of(ResidueKind::VmProcess, "process-9")],
        ),
    )
    .expect("record residue");
    transition(
        &fx,
        &new,
        &[
            (MicroVmState::Preparing, MicroVmState::Booting),
            (MicroVmState::Booting, MicroVmState::Ready),
            (MicroVmState::Ready, MicroVmState::Stopping),
        ],
    );
    let blocked = fx.run(fx.store.transition_microvm_state(
        id.clone(),
        MicroVmState::Stopping,
        MicroVmState::Stopped,
    ));
    assert!(matches!(blocked, Err(Error::MicroVmTeardown { .. })));
    fx.run(fx.store.record_microvm_residue(id, Vec::new())).expect("clear residue");
    transition(&fx, &new, &[(MicroVmState::Stopping, MicroVmState::Stopped)]);
    assert!(fx.unsettled().is_empty());
}

#[test]
fn profile_revocation_is_durable_without_persisting_payload() {
    let fx = Fixture::open();
    let new = fx.record(9);
    fx.run(fx.store.record_microvm_preparing(new.clone())).expect("preparing");
    fx.run(fx.store.record_microvm_profile_revoked(new.session.session_id.clone()))
        .expect("revoked");
    let rows = fx.unsettled();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].oauth_revoked_at_ms.is_some());
    assert_eq!(rows[0].process_identity, new.process_identity);
}

#[test]
fn stopped_process_proof_requires_matching_identity_and_stop_state() {
    const SEED: u8 = 25;
    const STOPPED_IDENTITY: &str = "stopped-process-proof";
    let directory = scratch();
    let runtime = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
    let new = {
        let store = open_app_sql_store(directory.path()).expect("store");
        let run = agent_run(SEED);
        runtime.block_on(store.insert_agent_run(run.clone())).expect("run");
        let new = new_record(&run, SEED);
        let id = new.session.session_id.clone();
        runtime.block_on(store.record_microvm_preparing(new.clone())).expect("preparing");
        assert!(matches!(
            runtime.block_on(store.record_microvm_process_exited(
                id.clone(),
                new.process_identity.clone(),
                STOPPED_IDENTITY.to_owned()
            )),
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::StaleFence, .. })
        ));
        runtime
            .block_on(store.transition_microvm_state(
                id.clone(),
                MicroVmState::Preparing,
                MicroVmState::Failed,
            ))
            .expect("failed");
        assert!(matches!(
            runtime.block_on(store.record_microvm_process_exited(
                id.clone(),
                "different-process".to_owned(),
                STOPPED_IDENTITY.to_owned()
            )),
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::StaleFence, .. })
        ));
        runtime
            .block_on(store.record_microvm_process_exited(
                id,
                new.process_identity.clone(),
                STOPPED_IDENTITY.to_owned(),
            ))
            .expect("persist exit proof");
        new
    };
    let reopened = open_app_sql_store(directory.path()).expect("reopen");
    let rows = runtime.block_on(reopened.list_unsettled_microvms()).expect("persisted rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].process_identity, STOPPED_IDENTITY);
    assert_eq!(rows[0].session.session_id, new.session.session_id);
}
