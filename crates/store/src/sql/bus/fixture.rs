use std::path::Path;

use shared_errors::Result;

use super::{AGENT_RUN_KIND, AGENT_SESSION_KIND, HUMAN_KIND, RUN_RUNNING, accepting_mailbox};
use super::{
    AGENT_RUNS, BUS_DELIVERIES, BUS_GRANTS, BUS_MAILBOXES, BUS_MESSAGES, BUS_PRINCIPALS,
    BUS_RETENTION_CURSOR, BUS_THREADS, RecordKey, Tx, WriteSet, load_clock, load_cursor,
    message_record_by_id, principal_key, run_key, stage_message, stage_message_delete,
    stage_new_principal, stage_run,
};

const FIXTURE_CHUNK: usize = 40;
const BINDING_FIXTURE_CHUNK: usize = 1_000;
const SAMPLE_FIXTURE_CHUNK: usize = 1_000;
const NOTE_THREAD_KIND: &str = "note";
const FIXTURE_RUN_GROUP: &str = "group";
const FIXTURE_REPOSITORY: &str = "repo";
const FIXTURE_RUN_KIND: &str = "local_task";
const FIXTURE_TASK_REF: &str = "task";
const FIXTURE_ISOLATION: &str = "micro_vm";
const FIXTURE_DISPOSITION: &str = "active";
const FIXTURE_LEASE: &str = "lease";
pub use crate::agent_records::{
    StoredAgentArtifact, StoredAgentRun, StoredBusDeliveryRow, StoredBusGrant, StoredBusMailboxRow,
    StoredBusMessage, StoredBusPrincipal, StoredBusRetentionCursor, StoredBusThread,
    StoredMicroVmSession, StoredModelPoolBinding, StoredModelPoolCapacitySample,
    StoredPoolHistoryRetention,
};
use crate::durable_engine::DurableEngine;
use crate::engine::{
    AGENT_ARTIFACTS, AGENT_ARTIFACTS_BY_RUN, MODEL_POOL_BINDINGS, MODEL_POOL_CAPACITY_SAMPLES,
    RecordVersion,
};
use crate::sql::microvm::stage_session_insert;
use crate::sql::model_account_pool::{capacity_sample_key, stage_binding_put};
use crate::sql::open::durable_engine_path;
use crate::sql::pool_history_retention::load_record;

pub struct BusFixture {
    durable: DurableEngine,
}

impl BusFixture {
    pub fn open(app_data_dir: &Path) -> Result<Self> {
        Ok(Self { durable: DurableEngine::open(&durable_engine_path(app_data_dir))? })
    }

    pub fn put_principal(&self, principal: &StoredBusPrincipal) -> Result<()> {
        self.put_principals(std::slice::from_ref(principal))
    }

    pub fn put_principals(&self, principals: &[StoredBusPrincipal]) -> Result<()> {
        for chunk in principals.chunks(FIXTURE_CHUNK) {
            self.durable.commit_optimistic(|snapshot| {
                let mut writes = WriteSet::new();
                for principal in chunk {
                    match snapshot.get(&BUS_PRINCIPALS, &principal_key(&principal.id))? {
                        Some(existing) => writes.put_if(
                            &BUS_PRINCIPALS,
                            &principal_key(&principal.id),
                            existing.version,
                            principal,
                        )?,
                        None => stage_new_principal(&mut writes, principal)?,
                    }
                }
                Ok((writes, ()))
            })?;
        }
        Ok(())
    }

    pub fn put_accepting_mailbox(&self, principal_id: &str, changed_at_ms: i64) -> Result<()> {
        self.put_mailbox(&accepting_mailbox(principal_id, changed_at_ms))
    }

    pub fn put_mailbox(&self, mailbox: &StoredBusMailboxRow) -> Result<()> {
        self.durable.put(&BUS_MAILBOXES, &principal_key(&mailbox.principal_id), mailbox)
    }

    pub fn put_thread(&self, thread: &StoredBusThread) -> Result<()> {
        self.durable.put(&BUS_THREADS, &principal_key(&thread.id), thread)
    }

    pub fn put_run(&self, run: &StoredAgentRun) -> Result<()> {
        self.durable.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            stage_run(snapshot, &mut writes, run)?;
            Ok((writes, ()))
        })
    }

    pub fn append_message(&self, message: StoredBusMessage) -> Result<i64> {
        Ok(self.append_messages(vec![message])?[0])
    }

    pub fn append_messages(&self, messages: Vec<StoredBusMessage>) -> Result<Vec<i64>> {
        let mut sequences = Vec::with_capacity(messages.len());
        for chunk in messages.chunks(FIXTURE_CHUNK) {
            sequences.extend(self.durable.commit_optimistic(|snapshot| {
                let mut tx = Tx::new(snapshot);
                let mut assigned = Vec::with_capacity(chunk.len());
                for message in chunk {
                    let seq = tx.next_seq()?;
                    stage_message(&mut tx.writes, &StoredBusMessage { seq, ..message.clone() })?;
                    assigned.push(seq);
                }
                Ok((tx.finish()?, assigned))
            })?);
        }
        Ok(sequences)
    }

    pub fn delete_message(&self, id: &str) -> Result<()> {
        self.durable.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            if let Some(record) = message_record_by_id(snapshot, id)? {
                stage_message_delete(&mut writes, &record)?;
            }
            Ok((writes, ()))
        })
    }

    pub fn put_delivery(&self, row: StoredBusDeliveryRow) -> Result<()> {
        self.put_deliveries(vec![row])
    }

    pub fn put_deliveries(&self, rows: Vec<StoredBusDeliveryRow>) -> Result<()> {
        for chunk in rows.chunks(FIXTURE_CHUNK) {
            self.durable.commit_optimistic(|snapshot| {
                let mut tx = Tx::new(snapshot);
                for row in chunk {
                    tx.put_delivery(row.clone())?;
                }
                Ok((tx.finish()?, ()))
            })?;
        }
        Ok(())
    }

    pub fn clock_floor(&self) -> Result<i64> {
        Ok(load_clock(&self.durable.snapshot()?)?.1.last_seen_ms)
    }

    pub fn principals(&self) -> Result<Vec<StoredBusPrincipal>> {
        Ok(self.durable.scan(&BUS_PRINCIPALS)?.into_iter().map(|(_, r)| r.value).collect())
    }

    pub fn mailboxes(&self) -> Result<Vec<StoredBusMailboxRow>> {
        Ok(self.durable.scan(&BUS_MAILBOXES)?.into_iter().map(|(_, r)| r.value).collect())
    }

    pub fn grants(&self) -> Result<Vec<StoredBusGrant>> {
        Ok(self.durable.scan(&BUS_GRANTS)?.into_iter().map(|(_, r)| r.value).collect())
    }

    pub fn messages(&self) -> Result<Vec<StoredBusMessage>> {
        Ok(self.durable.scan(&BUS_MESSAGES)?.into_iter().map(|(_, r)| r.value).collect())
    }

    pub fn deliveries(&self) -> Result<Vec<StoredBusDeliveryRow>> {
        Ok(self.durable.scan(&BUS_DELIVERIES)?.into_iter().map(|(_, r)| r.value).collect())
    }

    pub fn runs(&self) -> Result<Vec<StoredAgentRun>> {
        Ok(self.durable.scan(&AGENT_RUNS)?.into_iter().map(|(_, r)| r.value).collect())
    }

    pub fn put_model_pool_bindings(&self, bindings: &[StoredModelPoolBinding]) -> Result<()> {
        for chunk in bindings.chunks(BINDING_FIXTURE_CHUNK) {
            self.durable.commit_optimistic(|_| {
                let mut writes = WriteSet::new();
                for binding in chunk {
                    stage_binding_put(&mut writes, None, binding)?;
                }
                Ok((writes, ()))
            })?;
        }
        Ok(())
    }

    pub fn model_pool_bindings(&self) -> Result<Vec<StoredModelPoolBinding>> {
        Ok(self.durable.scan(&MODEL_POOL_BINDINGS)?.into_iter().map(|(_, r)| r.value).collect())
    }

    pub fn put_capacity_samples(&self, samples: &[StoredModelPoolCapacitySample]) -> Result<()> {
        for chunk in samples.chunks(SAMPLE_FIXTURE_CHUNK) {
            self.durable.commit_optimistic(|snapshot| {
                let mut writes = WriteSet::new();
                for sample in chunk {
                    let key = capacity_sample_key(snapshot, sample.observed_at_ms)?;
                    writes.put(&MODEL_POOL_CAPACITY_SAMPLES, &key, sample)?;
                }
                Ok((writes, ()))
            })?;
        }
        Ok(())
    }

    pub fn capacity_samples(&self) -> Result<Vec<StoredModelPoolCapacitySample>> {
        Ok(self
            .durable
            .scan(&MODEL_POOL_CAPACITY_SAMPLES)?
            .into_iter()
            .map(|(_, r)| r.value)
            .collect())
    }

    pub fn put_artifacts(&self, artifacts: &[StoredAgentArtifact]) -> Result<()> {
        self.durable.commit_optimistic(|_| {
            let mut writes = WriteSet::new();
            for artifact in artifacts {
                writes.put_if(
                    &AGENT_ARTIFACTS,
                    &RecordKey::new().text(&artifact.id),
                    RecordVersion::ABSENT,
                    artifact,
                )?;
                writes.put_if(
                    &AGENT_ARTIFACTS_BY_RUN,
                    &run_key(&artifact.run_id).text(&artifact.id),
                    RecordVersion::ABSENT,
                    &artifact.id,
                )?;
            }
            Ok((writes, ()))
        })
    }

    pub fn clear_capacity_samples(&self) -> Result<()> {
        self.durable.commit_optimistic(|_| {
            let mut writes = WriteSet::new();
            writes.delete_prefix(&MODEL_POOL_CAPACITY_SAMPLES, &RecordKey::new())?;
            Ok((writes, ()))
        })
    }

    pub fn pool_history_retention(&self) -> Result<Option<StoredPoolHistoryRetention>> {
        Ok(load_record(&self.durable.snapshot()?)?.map(|record| record.value))
    }

    pub fn put_microvm_session(&self, session: &StoredMicroVmSession) -> Result<()> {
        self.durable.commit_optimistic(|_| {
            let mut writes = WriteSet::new();
            stage_session_insert(&mut writes, session)?;
            Ok((writes, ()))
        })
    }

    pub fn retention_cursor(&self) -> Result<StoredBusRetentionCursor> {
        Ok(load_cursor(&self.durable.snapshot()?)?.1)
    }

    pub fn put_retention_cursor(&self, cursor: &StoredBusRetentionCursor) -> Result<()> {
        self.durable.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let (version, _) = load_cursor(snapshot)?;
            writes.put_if(&BUS_RETENTION_CURSOR, &RecordKey::new(), version, cursor)?;
            Ok((writes, ()))
        })
    }
}

impl StoredBusPrincipal {
    pub fn agent_run(run_id: &str, owner: Option<(&str, i64)>, created_at_ms: i64) -> Self {
        Self {
            id: run_id.to_owned(),
            kind: AGENT_RUN_KIND.to_owned(),
            run_id: Some(run_id.to_owned()),
            session_id: None,
            repository_id: None,
            owner_instance: owner.map(|(instance, _)| instance.to_owned()),
            owner_fence: owner.map_or(0, |(_, fence)| fence),
            created_at_ms,
            retired_at_ms: None,
        }
    }

    pub fn agent_session(
        id: &str,
        run_id: &str,
        session_id: &str,
        owner: Option<(&str, i64)>,
        created_at_ms: i64,
    ) -> Self {
        Self {
            id: id.to_owned(),
            kind: AGENT_SESSION_KIND.to_owned(),
            session_id: Some(session_id.to_owned()),
            ..Self::agent_run(run_id, owner, created_at_ms)
        }
    }

    pub fn human(id: &str, created_at_ms: i64) -> Self {
        Self {
            id: id.to_owned(),
            kind: HUMAN_KIND.to_owned(),
            run_id: None,
            session_id: None,
            repository_id: None,
            owner_instance: None,
            owner_fence: 0,
            created_at_ms,
            retired_at_ms: None,
        }
    }
}

impl StoredBusThread {
    pub fn note(id: &str, created_at_ms: i64) -> Self {
        Self {
            id: id.to_owned(),
            kind: NOTE_THREAD_KIND.to_owned(),
            repository_id: None,
            review_ref: None,
            created_at_ms,
            closed_at_ms: None,
        }
    }
}

impl StoredAgentRun {
    pub fn running(run_id: &str, owner: &str, fence: i64, resume_session_id: Option<&str>) -> Self {
        Self {
            run_id: run_id.to_owned(),
            run_group_id: FIXTURE_RUN_GROUP.to_owned(),
            repository_id: FIXTURE_REPOSITORY.to_owned(),
            worktree_id: None,
            worktree_path: None,
            worktree_admin_identity: None,
            kind: FIXTURE_RUN_KIND.to_owned(),
            task_ref: FIXTURE_TASK_REF.to_owned(),
            state: RUN_RUNNING.to_owned(),
            required_isolation: FIXTURE_ISOLATION.to_owned(),
            actual_isolation: None,
            attempt: 0,
            revision: 0,
            lease_id: Some(FIXTURE_LEASE.to_owned()),
            lease_fence: Some(fence),
            owner_instance_id: Some(owner.to_owned()),
            disposition: FIXTURE_DISPOSITION.to_owned(),
            failure_code: None,
            created_at_ms: 1,
            updated_at_ms: 1,
            ended_at_ms: None,
            input_json: None,
            source_worktree_path: None,
            waiting_reset_at_ms: None,
            resume_session_id: resume_session_id.map(str::to_owned),
            display_name: None,
            provider: None,
            ticket_ref: None,
        }
    }
}
