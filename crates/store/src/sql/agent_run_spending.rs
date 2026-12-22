use shared_errors::Result;
use shared_types::account_registry::RunSpendingLimit;
use shared_types::agent_runtime::AgentRunId;

use crate::agent_records::StoredSpending;
use crate::engine::{
    AGENT_RUN_SPENDING, FLOW_EXECUTION_RUNS, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::sql::agent_runs::run_key;
use crate::sql::worker::{SqlStore, payload_bytes_of};

const NO_FLOW_SPENDING: u64 = 0;

#[derive(Debug, Clone)]
pub struct RunSpending {
    pub run_id: AgentRunId,
    pub session: String,
    pub limit: RunSpendingLimit,
    pub flow_limit: Option<RunSpendingLimit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SpendingAdmission {
    Reserved(u64),
    Busy,
    Exhausted,
}

impl SpendingAdmission {
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Reserved(first), Self::Reserved(second)) => Self::Reserved(first.min(second)),
            _ => self.max(other),
        }
    }
}

struct Ledger {
    key: RecordKey,
    version: RecordVersion,
    value: StoredSpending,
}

impl Ledger {
    fn load(snapshot: &Snapshot, owner: &str, limit: RunSpendingLimit) -> Result<Self> {
        let key = run_key(owner).text(limit.unit());
        let (version, value) = match snapshot.get(&AGENT_RUN_SPENDING, &key)? {
            Some(record) => (record.version, record.value),
            None => (RecordVersion::ABSENT, StoredSpending::default()),
        };
        Ok(Self { key, version, value })
    }

    fn of_flow(snapshot: &Snapshot, spending: &RunSpending) -> Result<Option<Self>> {
        snapshot
            .get(&FLOW_EXECUTION_RUNS, &run_key(&spending.run_id.to_hex()))?
            .map(|execution| Self::load(snapshot, &execution.value, spending.limit))
            .transpose()
    }

    fn admission(&self, least: u64, most: u64, limit: u64) -> SpendingAdmission {
        let unspent = limit.saturating_sub(self.value.used);
        let left = unspent.saturating_sub(self.value.reserved);
        if least <= unspent && (left < least || (left < most && most <= unspent)) {
            SpendingAdmission::Busy
        } else if least <= left {
            SpendingAdmission::Reserved(most.min(left))
        } else {
            SpendingAdmission::Exhausted
        }
    }

    fn settle(&mut self, reserved: u64, charged: u64) {
        self.value.reserved = self.value.reserved.saturating_sub(reserved);
        self.value.used = self.value.used.saturating_add(charged);
    }

    fn put(&self, writes: &mut WriteSet) -> Result<()> {
        writes.put_if(&AGENT_RUN_SPENDING, &self.key, self.version, &self.value)
    }
}

fn stage_claim(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    spending: &RunSpending,
    least: u64,
    most: u64,
) -> Result<SpendingAdmission> {
    let owner = spending.run_id.to_hex();
    let mut run = Ledger::load(snapshot, &owner, spending.limit)?;
    let mut flow = Ledger::of_flow(snapshot, spending)?;
    if run.value.session != spending.session {
        let abandoned = run.value.reserved;
        run.settle(abandoned, abandoned);
        run.value.session.clone_from(&spending.session);
        if let Some(flow) = &mut flow {
            flow.settle(abandoned, abandoned);
        }
    }
    let spent_in_another_unit =
        snapshot.scan_prefix(&AGENT_RUN_SPENDING, &run_key(&owner))?.iter().any(|(key, ledger)| {
            *key != run.key && (ledger.value.used > 0 || ledger.value.reserved > 0)
        });
    let mut admission = run.admission(least, most, spending.limit.units());
    if spent_in_another_unit {
        admission = SpendingAdmission::Exhausted;
    }
    if let Some(flow) = &flow {
        let limit = spending.flow_limit.map_or(NO_FLOW_SPENDING, RunSpendingLimit::units);
        admission = admission.and(flow.admission(least, most, limit));
    }
    if let SpendingAdmission::Reserved(amount) = admission {
        for mut ledger in std::iter::once(run).chain(flow) {
            ledger.value.reserved = ledger.value.reserved.saturating_add(amount);
            ledger.put(writes)?;
        }
    }
    Ok(admission)
}

fn stage_settlement(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    spending: &RunSpending,
    reserved: u64,
    charged: u64,
) -> Result<()> {
    let run = Ledger::load(snapshot, &spending.run_id.to_hex(), spending.limit)?;
    if run.value.session != spending.session {
        return Ok(());
    }
    for mut ledger in std::iter::once(run).chain(Ledger::of_flow(snapshot, spending)?) {
        ledger.settle(reserved, charged);
        ledger.put(writes)?;
    }
    Ok(())
}

pub(crate) fn stage_restart(snapshot: &Snapshot, writes: &mut WriteSet, owner: &str) -> Result<()> {
    for (key, ledger) in snapshot.scan_prefix(&AGENT_RUN_SPENDING, &run_key(owner))? {
        let restarted = StoredSpending::default();
        writes.put_if(&AGENT_RUN_SPENDING, &key, ledger.version, &restarted)?;
    }
    Ok(())
}

impl SqlStore {
    pub async fn claim_run_spending(
        &self,
        spending: RunSpending,
        least: u64,
        most: u64,
    ) -> Result<SpendingAdmission> {
        self.commit_runs(payload_bytes_of(&spending)?, move |snapshot, writes| {
            stage_claim(snapshot, writes, &spending, least, most)
        })
        .await
    }

    pub async fn settle_run_spending(
        &self,
        spending: RunSpending,
        reserved: u64,
        charged: u64,
    ) -> Result<()> {
        self.commit_runs(payload_bytes_of(&spending)?, move |snapshot, writes| {
            stage_settlement(snapshot, writes, &spending, reserved, charged)
        })
        .await
    }

    pub async fn restart_spending(&self, owners: Vec<String>) -> Result<()> {
        self.commit_runs(payload_bytes_of(&owners)?, move |snapshot, writes| {
            owners.iter().try_for_each(|owner| stage_restart(snapshot, writes, owner))
        })
        .await
    }

    pub async fn any_run_spending(&self, run_ids: Vec<String>) -> Result<bool> {
        self.read_runs(move |snapshot| {
            for run_id in &run_ids {
                if snapshot.any_in_prefix(&AGENT_RUN_SPENDING, &run_key(run_id), |_| true)? {
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .await
    }
}
