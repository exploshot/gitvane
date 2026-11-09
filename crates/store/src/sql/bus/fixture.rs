use std::path::Path;

use shared_errors::Result;

use super::{
    AGENT_RUNS, BUS_DELIVERIES, BUS_GRANTS, BUS_MAILBOXES, BUS_MESSAGES, BUS_PRINCIPALS,
    BUS_RETENTION_CURSOR, BUS_THREADS, RecordKey, Tx, WriteSet, load_clock, load_cursor,
    message_record_by_id, principal_key, stage_message, stage_message_delete, stage_new_principal,
    stage_run,
};

const FIXTURE_CHUNK: usize = 40;
pub use crate::agent_records::{
    StoredAgentRun, StoredBusDeliveryRow, StoredBusGrant, StoredBusMailboxRow, StoredBusMessage,
    StoredBusPrincipal, StoredBusRetentionCursor, StoredBusThread,
};
use crate::durable_engine::DurableEngine;
use crate::sql::open::sql_database_path;

pub struct BusFixture {
    durable: DurableEngine,
}

impl BusFixture {
    pub fn open(app_data_dir: &Path) -> Result<Self> {
        Ok(Self { durable: DurableEngine::open(&sql_database_path(app_data_dir))? })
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
