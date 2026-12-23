#![allow(dead_code)]

use serde::{Serialize, de::DeserializeOwned};
use shared_errors::Result;
use std::path::Path;
use store::engine::*;
#[path = "../../src/agent_records.rs"]
mod records;
pub use records::{
    StoredAgentRun, StoredBusDeliveryRow, StoredBusGrant, StoredBusMailboxRow, StoredBusMessage,
    StoredBusPrincipal, StoredBusThread, StoredModelPoolBinding, StoredModelPoolCapacitySample,
    StoredPoolHistoryRetention,
};

const AGENT_RUN_KIND: &str = "agent_run";
const AGENT_SESSION_KIND: &str = "agent_session";
const HUMAN_KIND: &str = "human";
const RUN_RUNNING: &str = "running";
const NOTE_THREAD_KIND: &str = "note";
const FIXTURE_RUN_GROUP: &str = "group";
const FIXTURE_REPOSITORY: &str = "repo";
const FIXTURE_RUN_KIND: &str = "localTask";
const FIXTURE_TASK_REF: &str = "task";
const FIXTURE_ISOLATION: &str = "microVm";
const FIXTURE_DISPOSITION: &str = "active";
const FIXTURE_LEASE: &str = "lease";

fn convert<T: DeserializeOwned>(value: &impl Serialize) -> T {
    serde_json::from_value(serde_json::to_value(value).expect("encode fixture record"))
        .expect("decode fixture record")
}

pub struct BusSeed {
    durable: Engine,
}

impl BusSeed {
    pub fn open(app_data_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(app_data_dir).expect("fixture directory");
        Ok(Self {
            durable: Engine::open(
                &app_data_dir.join(store::DURABLE_ENGINE_FILE_NAME),
                DEFAULT_COMMIT_LIMITS,
            )?,
        })
    }

    pub fn put_principal(&self, principal: &StoredBusPrincipal) -> Result<()> {
        self.put_principals(std::slice::from_ref(principal))
    }

    pub fn put_principals(&self, principals: &[StoredBusPrincipal]) -> Result<()> {
        for chunk in principals.chunks(40) {
            self.durable.commit_optimistic(|snapshot| {
                let mut writes = WriteSet::new();
                for principal in chunk {
                    let key = RecordKey::new().text(&principal.id);
                    let value = convert(principal);
                    writes.put_if(
                        &BUS_PRINCIPALS,
                        &key,
                        snapshot.version(&BUS_PRINCIPALS, &key)?,
                        &value,
                    )?;
                    if let Some(run_id) = &principal.run_id {
                        writes.put(
                            &BUS_PRINCIPALS_BY_RUN,
                            &RecordKey::new().text(run_id).text(&principal.id),
                            &principal.id,
                        )?;
                    }
                }
                Ok((writes, ()))
            })?;
        }
        Ok(())
    }

    pub fn put_accepting_mailbox(&self, principal_id: &str, changed_at_ms: i64) -> Result<()> {
        self.put_mailbox(&StoredBusMailboxRow {
            principal_id: principal_id.to_owned(),
            mode: "accept".to_owned(),
            pending_cap: 50,
            changed_at_ms,
            revision: 0,
        })
    }

    pub fn put_mailbox(&self, mailbox: &StoredBusMailboxRow) -> Result<()> {
        let mut writes = WriteSet::new();
        writes.put(
            &BUS_MAILBOXES,
            &RecordKey::new().text(&mailbox.principal_id),
            &convert(mailbox),
        )?;
        self.durable.submit(writes)?.wait()?;
        Ok(())
    }

    pub fn put_thread(&self, thread: &StoredBusThread) -> Result<()> {
        let mut writes = WriteSet::new();
        writes.put(&BUS_THREADS, &RecordKey::new().text(&thread.id), &convert(thread))?;
        self.durable.submit(writes)?.wait()?;
        Ok(())
    }

    pub fn put_run(&self, run: &StoredAgentRun) -> Result<()> {
        self.durable.commit_optimistic(|snapshot| {
            let mut writes = WriteSet::new();
            let key = RecordKey::new().text(&run.run_id);
            let previous = snapshot.get(&AGENT_RUNS, &key)?;
            if let Some(previous) = &previous
                && previous.value.resume_session_id != run.resume_session_id
                && let Some(session) = &previous.value.resume_session_id
            {
                writes.delete(
                    &AGENT_RUNS_BY_SESSION,
                    &RecordKey::new().text(session).text(&run.run_id),
                )?;
            }
            writes.put_if(
                &AGENT_RUNS,
                &key,
                previous.map_or(RecordVersion::ABSENT, |r| r.version),
                &convert(run),
            )?;
            writes.put(
                &AGENT_RUNS_BY_GROUP,
                &RecordKey::new().text(&run.run_group_id).text(&run.run_id),
                &(),
            )?;
            if let Some(session) = &run.resume_session_id {
                writes.put(
                    &AGENT_RUNS_BY_SESSION,
                    &RecordKey::new().text(session).text(&run.run_id),
                    &(),
                )?;
            }
            Ok((writes, ()))
        })
    }

    pub fn append_message(&self, message: StoredBusMessage) -> Result<i64> {
        Ok(self.append_messages(vec![message])?[0])
    }

    pub fn append_messages(&self, messages: Vec<StoredBusMessage>) -> Result<Vec<i64>> {
        let mut sequences = Vec::new();
        for chunk in messages.chunks(40) {
            sequences.extend(self.durable.commit_optimistic(|snapshot| {
                let mut writes = WriteSet::new();
                let mut clock: records::StoredBusClockState = snapshot
                    .get(&BUS_CLOCK_STATE, &RecordKey::new())?
                    .map_or(records::StoredBusClockState { last_seen_ms: 0, last_seq: 0 }, |r| {
                        convert(&r.value)
                    });
                let mut assigned = Vec::new();
                for message in chunk {
                    clock.last_seq += 1;
                    let message = StoredBusMessage { seq: clock.last_seq, ..message.clone() };
                    writes.put(
                        &BUS_MESSAGES,
                        &RecordKey::new().i64(message.seq),
                        &convert(&message),
                    )?;
                    writes.put(
                        &BUS_MESSAGES_BY_ID,
                        &RecordKey::new().text(&message.id),
                        &message.seq,
                    )?;
                    writes.put(
                        &BUS_MESSAGES_BY_IDEMPOTENCY,
                        &RecordKey::new().text(&message.sender_id).text(&message.idempotency_key),
                        &message.seq,
                    )?;
                    writes.put(
                        &BUS_MESSAGES_BY_SENT_AT,
                        &RecordKey::new().i64(message.sent_at_ms).i64(message.seq),
                        &message.seq,
                    )?;
                    writes.put(
                        &BUS_MESSAGES_BY_THREAD,
                        &RecordKey::new().text(&message.thread_id).i64(message.seq),
                        &message.seq,
                    )?;
                    if let Some(parent) = &message.parent_message_id {
                        writes.put(
                            &BUS_MESSAGES_BY_PARENT,
                            &RecordKey::new().text(parent).i64(message.seq),
                            &(),
                        )?;
                    }
                    assigned.push(message.seq);
                }
                writes.put(&BUS_CLOCK_STATE, &RecordKey::new(), &convert(&clock))?;
                Ok((writes, assigned))
            })?);
        }
        Ok(sequences)
    }

    pub fn put_delivery(&self, row: StoredBusDeliveryRow) -> Result<()> {
        self.put_deliveries(vec![row])
    }

    pub fn put_deliveries(&self, rows: Vec<StoredBusDeliveryRow>) -> Result<()> {
        for chunk in rows.chunks(40) {
            self.durable.commit_optimistic(|snapshot| {
                let mut writes = WriteSet::new();
                for row in chunk {
                    let key = RecordKey::new().text(&row.id);
                    if let Some(previous) = snapshot.get(&BUS_DELIVERIES, &key)? {
                        let previous: StoredBusDeliveryRow = convert(&previous.value);
                        writes
                            .delete(&BUS_DELIVERIES_BY_MESSAGE, &message_delivery_key(&previous))?;
                        writes.delete(
                            &BUS_DELIVERIES_BY_RECIPIENT_STATE,
                            &recipient_state_key(&previous),
                        )?;
                        if let Some(expiry) = lease_expiry_key(&previous) {
                            writes.delete(&BUS_DELIVERIES_BY_LEASE_EXPIRY, &expiry)?;
                        }
                    }
                    writes.put(&BUS_DELIVERIES, &key, &convert(row))?;
                    writes.put(&BUS_DELIVERIES_BY_MESSAGE, &message_delivery_key(row), &row.id)?;
                    writes.put(
                        &BUS_DELIVERIES_BY_RECIPIENT_STATE,
                        &recipient_state_key(row),
                        &row.id,
                    )?;
                    if let Some(expiry) = lease_expiry_key(row) {
                        writes.put(&BUS_DELIVERIES_BY_LEASE_EXPIRY, &expiry, &row.id)?;
                    }
                }
                Ok((writes, ()))
            })?;
        }
        Ok(())
    }

    pub fn set_clock_last_seen(&self, last_seen_ms: i64) -> Result<()> {
        self.durable.commit_optimistic(|snapshot| {
            let key = RecordKey::new();
            let mut clock: records::StoredBusClockState = snapshot
                .get(&BUS_CLOCK_STATE, &key)?
                .map_or(records::StoredBusClockState { last_seen_ms: 0, last_seq: 0 }, |r| {
                    convert(&r.value)
                });
            clock.last_seen_ms = last_seen_ms;
            let mut writes = WriteSet::new();
            writes.put(&BUS_CLOCK_STATE, &key, &convert(&clock))?;
            Ok((writes, ()))
        })
    }

    pub fn principals(&self) -> Result<Vec<StoredBusPrincipal>> {
        Ok(self
            .durable
            .snapshot()?
            .scan_prefix(&BUS_PRINCIPALS, &RecordKey::new())?
            .into_iter()
            .map(|(_, r)| convert(&r.value))
            .collect())
    }
    pub fn mailboxes(&self) -> Result<Vec<StoredBusMailboxRow>> {
        Ok(self
            .durable
            .snapshot()?
            .scan_prefix(&BUS_MAILBOXES, &RecordKey::new())?
            .into_iter()
            .map(|(_, r)| convert(&r.value))
            .collect())
    }
    pub fn grants(&self) -> Result<Vec<StoredBusGrant>> {
        Ok(self
            .durable
            .snapshot()?
            .scan_prefix(&BUS_GRANTS, &RecordKey::new())?
            .into_iter()
            .map(|(_, r)| convert(&r.value))
            .collect())
    }
    pub fn messages(&self) -> Result<Vec<StoredBusMessage>> {
        Ok(self
            .durable
            .snapshot()?
            .scan_prefix(&BUS_MESSAGES, &RecordKey::new())?
            .into_iter()
            .map(|(_, r)| convert(&r.value))
            .collect())
    }
    pub fn deliveries(&self) -> Result<Vec<StoredBusDeliveryRow>> {
        Ok(self
            .durable
            .snapshot()?
            .scan_prefix(&BUS_DELIVERIES, &RecordKey::new())?
            .into_iter()
            .map(|(_, r)| convert(&r.value))
            .collect())
    }
    pub fn runs(&self) -> Result<Vec<StoredAgentRun>> {
        Ok(self
            .durable
            .snapshot()?
            .scan_prefix(&AGENT_RUNS, &RecordKey::new())?
            .into_iter()
            .map(|(_, r)| convert(&r.value))
            .collect())
    }

    pub fn put_model_pool_bindings(&self, bindings: &[StoredModelPoolBinding]) -> Result<()> {
        for chunk in bindings.chunks(40) {
            let mut writes = WriteSet::new();
            for binding in chunk {
                writes.put(
                    &MODEL_POOL_BINDINGS,
                    &RecordKey::new().text(&binding.run_id).i64(binding.generation),
                    &convert(binding),
                )?;
                let reference = (binding.run_id.clone(), binding.generation);
                if let Some(taken) = binding.taken_at_ms {
                    writes.put(
                        &MODEL_POOL_BINDINGS_BY_ACCOUNT,
                        &RecordKey::new()
                            .text(&binding.account_id)
                            .i64(taken)
                            .text(&binding.run_id)
                            .i64(binding.generation),
                        &reference,
                    )?;
                }
                if let Some(released) = binding.released_at_ms {
                    writes.put(
                        &MODEL_POOL_BINDINGS_BY_RELEASE,
                        &RecordKey::new()
                            .i64(released)
                            .text(&binding.run_id)
                            .i64(binding.generation),
                        &reference,
                    )?;
                }
            }
            self.durable.submit(writes)?.wait()?;
        }
        Ok(())
    }

    pub fn model_pool_bindings(&self) -> Result<Vec<StoredModelPoolBinding>> {
        Ok(self
            .durable
            .snapshot()?
            .scan_prefix(&MODEL_POOL_BINDINGS, &RecordKey::new())?
            .into_iter()
            .map(|(_, r)| convert(&r.value))
            .collect())
    }

    pub fn put_capacity_samples(&self, samples: &[StoredModelPoolCapacitySample]) -> Result<()> {
        for sample in samples {
            self.durable.commit_optimistic(|snapshot| {
                let prefix = RecordKey::new().i64(sample.observed_at_ms);
                let ordinal = snapshot
                    .scan_prefix(&MODEL_POOL_CAPACITY_SAMPLES, &prefix)?
                    .last()
                    .map_or(0, |(key, _)| key.trailing_u64().expect("sample ordinal") + 1);
                let mut writes = WriteSet::new();
                writes.put(&MODEL_POOL_CAPACITY_SAMPLES, &prefix.u64(ordinal), &convert(sample))?;
                Ok((writes, ()))
            })?;
        }
        Ok(())
    }

    pub fn capacity_samples(&self) -> Result<Vec<StoredModelPoolCapacitySample>> {
        Ok(self
            .durable
            .snapshot()?
            .scan_prefix(&MODEL_POOL_CAPACITY_SAMPLES, &RecordKey::new())?
            .into_iter()
            .map(|(_, r)| convert(&r.value))
            .collect())
    }
    pub fn pool_history_retention(&self) -> Result<Option<StoredPoolHistoryRetention>> {
        Ok(self
            .durable
            .snapshot()?
            .get(&POOL_HISTORY_RETENTION, &RecordKey::new())?
            .map(|r| convert(&r.value)))
    }
}

fn recipient_state_key(row: &StoredBusDeliveryRow) -> RecordKey {
    RecordKey::new().text(&row.recipient_id).text(&row.state).i64(row.message_seq).text(&row.id)
}
fn message_delivery_key(row: &StoredBusDeliveryRow) -> RecordKey {
    RecordKey::new().text(&row.message_id).text(&row.id)
}
fn lease_expiry_key(row: &StoredBusDeliveryRow) -> Option<RecordKey> {
    if row.state == "leased" {
        row.leased_until_ms.map(|expiry| RecordKey::new().i64(expiry).text(&row.id))
    } else {
        None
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
