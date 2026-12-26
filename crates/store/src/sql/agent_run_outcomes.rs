use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use shared_errors::{Error, Result};
use shared_types::AgentCli;
use shared_types::agent_runtime::{AgentRunId, validate_repository_id};
use shared_types::companion::without_phone_origin;

use crate::agent_records::{StoredAgentRunCommits, StoredAgentRunDelivery};
use crate::engine::{
    AGENT_RUN_COMMITS, AGENT_RUN_DELIVERIES, MODEL_POOL_BINDINGS, RecordKey, RecordVersion,
};
use crate::error::{store_err, store_failure};
use crate::sql::agent_runs::{all_runs, stage_event_clock};
use crate::sql::model_account_pool::SUBSCRIPTION_CLI_LANE;
use crate::sql::subjects::AGENT_RUN_DELIVERIES_TABLE;
use crate::sql::worker::{SqlStore, payload_bytes_of};

const TOOLS: &str = "list_agent_run_tools";
const INVALID_RUN: &str = "agent run id is invalid";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordedInput {
    selected_cli: Option<AgentCli>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentRunTool {
    pub cli: Option<AgentCli>,
    pub provider: Option<String>,
    pub display_name: Option<String>,
    pub subscription: bool,
}

fn delivery_key(delivery: &StoredAgentRunDelivery) -> RecordKey {
    RecordKey::new().text(&delivery.repository_id).text(&delivery.run_id)
}

fn invalid_run() -> Error {
    store_failure(TOOLS, AGENT_RUN_DELIVERIES_TABLE, INVALID_RUN)
}

impl SqlStore {
    pub async fn record_agent_run_delivery(&self, delivery: StoredAgentRunDelivery) -> Result<()> {
        validate_repository_id(&delivery.repository_id)?;
        self.commit_runs(payload_bytes_of(&delivery)?, move |snapshot, writes| {
            let key = delivery_key(&delivery);
            let stored = snapshot.get(&AGENT_RUN_DELIVERIES, &key)?;
            let version = stored.as_ref().map_or(RecordVersion::ABSENT, |record| record.version);
            if stored.is_some_and(|record| record.value.commits == delivery.commits) {
                return Ok(());
            }
            writes.put_if(&AGENT_RUN_DELIVERIES, &key, version, &delivery)
        })
        .await
    }

    pub async fn record_agent_run_commits(&self, written: StoredAgentRunCommits) -> Result<()> {
        validate_repository_id(&written.repository_id)?;
        self.commit_runs(payload_bytes_of(&written)?, move |snapshot, writes| {
            let key = RecordKey::new().text(&written.repository_id).text(&written.run_id);
            let stored = snapshot.get(&AGENT_RUN_COMMITS, &key)?;
            let version = stored.as_ref().map_or(RecordVersion::ABSENT, |record| record.version);
            let mut merged = written.clone();
            let known = stored.iter().flat_map(|record| record.value.commits.iter().cloned());
            merged.commits.extend(known);
            merged.commits.sort();
            merged.commits.dedup();
            if stored.is_some_and(|record| record.value.commits == merged.commits) {
                return Ok(());
            }
            writes.put_if(&AGENT_RUN_COMMITS, &key, version, &merged)?;
            stage_event_clock(snapshot, writes)?;
            Ok(())
        })
        .await
    }

    pub async fn list_agent_run_commits(
        &self,
        repository_id: String,
    ) -> Result<Vec<StoredAgentRunCommits>> {
        validate_repository_id(&repository_id)?;
        self.read_runs(move |snapshot| {
            let written =
                snapshot.scan_prefix(&AGENT_RUN_COMMITS, &RecordKey::new().text(&repository_id))?;
            Ok(written.into_iter().map(|(_, record)| record.value).collect())
        })
        .await
    }

    pub async fn settle_agent_run_deliveries(
        &self,
        settled: Vec<(StoredAgentRunDelivery, StoredAgentRunDelivery)>,
    ) -> Result<()> {
        if settled.is_empty() {
            return Ok(());
        }
        self.commit_runs(payload_bytes_of(&settled)?, move |snapshot, writes| {
            for (before, after) in &settled {
                let key = delivery_key(before);
                if let Some(record) = snapshot.get(&AGENT_RUN_DELIVERIES, &key)?
                    && record.value == *before
                {
                    writes.put_if(&AGENT_RUN_DELIVERIES, &key, record.version, after)?;
                }
            }
            Ok(())
        })
        .await
    }

    pub async fn list_agent_run_deliveries(
        &self,
        repository_id: String,
    ) -> Result<Vec<StoredAgentRunDelivery>> {
        validate_repository_id(&repository_id)?;
        self.read_runs(move |snapshot| {
            let deliveries = snapshot
                .scan_prefix(&AGENT_RUN_DELIVERIES, &RecordKey::new().text(&repository_id))?;
            Ok(deliveries.into_iter().map(|(_, record)| record.value).collect())
        })
        .await
    }

    pub async fn list_agent_run_tools(
        &self,
        repository_id: String,
    ) -> Result<HashMap<AgentRunId, AgentRunTool>> {
        validate_repository_id(&repository_id)?;
        self.read_runs(move |snapshot| {
            let mut vendors = HashMap::new();
            let mut subscriptions = HashSet::new();
            let mut other_lanes = HashSet::new();
            for (_, binding) in snapshot.scan_prefix(&MODEL_POOL_BINDINGS, &RecordKey::new())? {
                if binding.value.lane.as_deref() == Some(SUBSCRIPTION_CLI_LANE) {
                    subscriptions.insert(binding.value.run_id.clone());
                } else {
                    other_lanes.insert(binding.value.run_id.clone());
                }
                if let Some(vendor) = binding.value.vendor {
                    vendors.insert(binding.value.run_id, vendor);
                }
            }
            all_runs(snapshot)?
                .into_iter()
                .filter(|run| run.repository_id == repository_id)
                .map(|run| {
                    let input = run
                        .input_json
                        .map(|json| serde_json::from_str::<RecordedInput>(&json))
                        .transpose()
                        .map_err(store_err(TOOLS, AGENT_RUN_DELIVERIES_TABLE))?;
                    let tool = AgentRunTool {
                        cli: input.and_then(|input| input.selected_cli),
                        provider: vendors
                            .remove(&run.run_id)
                            .or(without_phone_origin(run.provider)),
                        display_name: run.display_name,
                        subscription: subscriptions.contains(&run.run_id)
                            && !other_lanes.contains(&run.run_id),
                    };
                    Ok((AgentRunId::try_from(run.run_id).map_err(|_| invalid_run())?, tool))
                })
                .collect()
        })
        .await
    }
}
