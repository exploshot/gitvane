use serde::{Deserialize, Serialize};
use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{FlowDefinition, FlowRecord, FlowSimulation, FlowSummary, FlowVersion};

use crate::engine::{
    FLOW_DEFINITIONS, FLOW_SIMULATIONS, FLOW_VERSIONS, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::sql::worker::{SqlStore, payload_bytes_of};

const MAX_STORED_FLOWS: usize = 1_000;
const MAX_RECORDED_SIMULATIONS: usize = 100;
const MAX_STORED_JSON_BYTES: usize = 250_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredFlow {
    id: String,
    name: String,
    archived: bool,
    draft_json: String,
    latest_version: u32,
}

pub(crate) struct LoadedFlow {
    pub(crate) record: FlowRecord,
    pub(crate) version: RecordVersion,
}

fn rejected(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

fn flow_key(id: &str) -> RecordKey {
    RecordKey::new().text(id)
}

fn version_key(id: &str, number: u32) -> RecordKey {
    RecordKey::new().text(id).u32(number)
}

fn simulation_key(id: &str, sequence: u64) -> RecordKey {
    RecordKey::new().text(id).u64(sequence)
}

fn serialize<T: serde::Serialize>(value: &T) -> Result<String> {
    let json = serde_json::to_string(value).map_err(|_| rejected(FlowRejection::Size))?;
    if json.len() > MAX_STORED_JSON_BYTES {
        return Err(rejected(FlowRejection::Size));
    }
    Ok(json)
}

fn deserialize<T: serde::de::DeserializeOwned>(json: &str) -> Result<T> {
    if json.len() > MAX_STORED_JSON_BYTES {
        return Err(rejected(FlowRejection::Size));
    }
    serde_json::from_str(json).map_err(|_| rejected(FlowRejection::Yaml))
}

impl StoredFlow {
    fn summary(&self) -> FlowSummary {
        FlowSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            archived: self.archived,
            latest_version: self.latest_version,
        }
    }
}

fn list_stored(snapshot: &Snapshot) -> Result<Vec<StoredFlow>> {
    let mut flows: Vec<StoredFlow> = snapshot
        .scan_prefix(&FLOW_DEFINITIONS, &RecordKey::new())?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect();
    if flows.len() > MAX_STORED_FLOWS {
        return Err(rejected(FlowRejection::Size));
    }
    flows.sort_by(|left, right| (&left.name, &left.id).cmp(&(&right.name, &right.id)));
    Ok(flows)
}

pub(crate) fn list_flows(snapshot: &Snapshot) -> Result<Vec<FlowSummary>> {
    Ok(list_stored(snapshot)?.iter().map(StoredFlow::summary).collect())
}

pub(crate) fn load_flow(snapshot: &Snapshot, id: &str) -> Result<LoadedFlow> {
    let stored = snapshot
        .get(&FLOW_DEFINITIONS, &flow_key(id))?
        .ok_or_else(|| rejected(FlowRejection::NotFound))?;
    let draft: FlowDefinition = deserialize(&stored.value.draft_json)?;
    if draft.id != id || stored.value.id != id {
        return Err(rejected(FlowRejection::Identity));
    }
    let versions = snapshot
        .scan_prefix(&FLOW_VERSIONS, &flow_key(id))?
        .into_iter()
        .map(|(_, entry)| {
            let (number, json) = entry.value;
            let definition: FlowDefinition = deserialize(&json)?;
            if definition.id != id {
                return Err(rejected(FlowRejection::Identity));
            }
            Ok(FlowVersion { number, definition })
        })
        .collect::<Result<Vec<_>>>()?;
    let simulations = snapshot
        .scan_prefix(&FLOW_SIMULATIONS, &flow_key(id))?
        .into_iter()
        .rev()
        .take(MAX_RECORDED_SIMULATIONS)
        .map(|(_, entry)| deserialize(&entry.value.1))
        .collect::<Result<Vec<_>>>()?;
    Ok(LoadedFlow {
        record: FlowRecord { summary: stored.value.summary(), draft, versions, simulations },
        version: stored.version,
    })
}

pub(crate) fn stage_remote_flow_version(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    version: &FlowVersion,
    validate: fn(&FlowDefinition) -> Result<()>,
) -> Result<()> {
    validate(&version.definition)?;
    if version.number == 0 {
        return Err(rejected(FlowRejection::VersionNotFound));
    }
    let id = &version.definition.id;
    let json = serialize(&version.definition)?;
    let existing = match load_flow(snapshot, id) {
        Ok(loaded) => Some(loaded),
        Err(Error::Flow { reason: FlowRejection::NotFound }) => None,
        Err(error) => return Err(error),
    };
    if let Some(loaded) = &existing {
        if loaded.record.summary.archived {
            return Err(rejected(FlowRejection::Checkpoint));
        }
        if let Some(saved) =
            loaded.record.versions.iter().find(|saved| saved.number == version.number)
        {
            if saved.definition != version.definition {
                return Err(rejected(FlowRejection::ExecutionChanged));
            }
            return Ok(());
        }
    } else if list_stored(snapshot)?.len() >= MAX_STORED_FLOWS {
        return Err(rejected(FlowRejection::Size));
    }
    writes.put_if(
        &FLOW_VERSIONS,
        &version_key(id, version.number),
        RecordVersion::ABSENT,
        &(version.number, json.clone()),
    )?;
    let latest_version = existing
        .as_ref()
        .map_or(version.number, |loaded| loaded.record.summary.latest_version.max(version.number));
    let stored = StoredFlow {
        id: id.clone(),
        name: existing.as_ref().map_or_else(
            || version.definition.name.clone(),
            |loaded| loaded.record.summary.name.clone(),
        ),
        archived: false,
        draft_json: existing.as_ref().map_or(Ok(json), |loaded| serialize(&loaded.record.draft))?,
        latest_version,
    };
    let expected = existing.as_ref().map_or(RecordVersion::ABSENT, |loaded| loaded.version);
    writes.put_if(&FLOW_DEFINITIONS, &flow_key(id), expected, &stored)?;
    Ok(())
}

impl SqlStore {
    pub async fn list_flows(&self) -> Result<Vec<FlowSummary>> {
        let durable = self.durable_handle();
        self.read(move |_| list_flows(&durable.snapshot()?)).await
    }

    pub async fn get_flow(&self, id: String) -> Result<FlowRecord> {
        let durable = self.durable_handle();
        self.read(move |_| Ok(load_flow(&durable.snapshot()?, &id)?.record)).await
    }

    pub async fn create_flow(&self, definition: FlowDefinition) -> Result<FlowRecord> {
        let json = serialize(&definition)?;
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&definition)?, move |_| {
            let key = flow_key(&definition.id);
            durable.commit_optimistic(|snapshot| {
                if list_stored(snapshot)?.len() >= MAX_STORED_FLOWS {
                    return Err(rejected(FlowRejection::Size));
                }
                if snapshot.version(&FLOW_DEFINITIONS, &key)? != RecordVersion::ABSENT {
                    return Err(rejected(FlowRejection::DuplicateId));
                }
                let stored = StoredFlow {
                    id: definition.id.clone(),
                    name: definition.name.clone(),
                    archived: false,
                    draft_json: json.clone(),
                    latest_version: 0,
                };
                let mut writes = WriteSet::new();
                writes.put_if(&FLOW_DEFINITIONS, &key, RecordVersion::ABSENT, &stored)?;
                let record = FlowRecord {
                    summary: stored.summary(),
                    draft: definition.clone(),
                    versions: Vec::new(),
                    simulations: Vec::new(),
                };
                Ok((writes, record))
            })
        })
        .await
    }

    pub async fn save_flow_draft(&self, definition: FlowDefinition) -> Result<FlowRecord> {
        let json = serialize(&definition)?;
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&definition)?, move |_| {
            durable.commit_optimistic(|snapshot| {
                let mut loaded = load_flow(snapshot, &definition.id)?;
                loaded.record.summary.name.clone_from(&definition.name);
                loaded.record.draft = definition.clone();
                let stored = StoredFlow {
                    id: definition.id.clone(),
                    name: definition.name.clone(),
                    archived: loaded.record.summary.archived,
                    draft_json: json.clone(),
                    latest_version: loaded.record.summary.latest_version,
                };
                let mut writes = WriteSet::new();
                writes.put_if(
                    &FLOW_DEFINITIONS,
                    &flow_key(&definition.id),
                    loaded.version,
                    &stored,
                )?;
                Ok((writes, loaded.record))
            })
        })
        .await
    }

    pub async fn save_flow_version(
        &self,
        id: String,
        validate: fn(&FlowDefinition) -> Result<()>,
    ) -> Result<FlowVersion> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&id)?, move |_| {
            durable.commit_optimistic(|snapshot| {
                let loaded = load_flow(snapshot, &id)?;
                validate(&loaded.record.draft)?;
                let number = loaded
                    .record
                    .summary
                    .latest_version
                    .checked_add(1)
                    .ok_or_else(|| rejected(FlowRejection::Version))?;
                let json = serialize(&loaded.record.draft)?;
                let stored = StoredFlow {
                    id: id.clone(),
                    name: loaded.record.summary.name.clone(),
                    archived: loaded.record.summary.archived,
                    draft_json: json.clone(),
                    latest_version: number,
                };
                let mut writes = WriteSet::new();
                writes.put_if(
                    &FLOW_VERSIONS,
                    &version_key(&id, number),
                    RecordVersion::ABSENT,
                    &(number, json),
                )?;
                writes.put_if(&FLOW_DEFINITIONS, &flow_key(&id), loaded.version, &stored)?;
                Ok((writes, FlowVersion { number, definition: loaded.record.draft }))
            })
        })
        .await
    }

    pub async fn set_flow_archived(&self, id: String, archived: bool) -> Result<FlowSummary> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&archived, &id))?, move |_| {
            durable.commit_optimistic(|snapshot| {
                let stored = snapshot
                    .get(&FLOW_DEFINITIONS, &flow_key(&id))?
                    .ok_or_else(|| rejected(FlowRejection::NotFound))?;
                let mut updated = stored.value.clone();
                updated.archived = archived;
                let mut writes = WriteSet::new();
                writes.put_if(&FLOW_DEFINITIONS, &flow_key(&id), stored.version, &updated)?;
                Ok((writes, updated.summary()))
            })
        })
        .await
    }

    pub async fn record_flow_simulation(
        &self,
        id: String,
        simulation: FlowSimulation,
    ) -> Result<FlowSimulation> {
        if simulation.definition.id != id {
            return Err(rejected(FlowRejection::Identity));
        }
        let json = serialize(&simulation)?;
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&id, &simulation))?, move |_| {
            durable.commit_optimistic(|snapshot| {
                load_flow(snapshot, &id)?;
                let existing = snapshot.scan_prefix(&FLOW_SIMULATIONS, &flow_key(&id))?;
                let sequence = existing
                    .last()
                    .map_or(Some(0), |(_, entry)| entry.value.0.checked_add(1))
                    .ok_or_else(|| rejected(FlowRejection::SimulationLimit))?;
                let mut writes = WriteSet::new();
                writes.put_if(
                    &FLOW_SIMULATIONS,
                    &simulation_key(&id, sequence),
                    RecordVersion::ABSENT,
                    &(sequence, json.clone()),
                )?;
                let surplus = (existing.len() + 1).saturating_sub(MAX_RECORDED_SIMULATIONS);
                for (_, entry) in existing.iter().take(surplus) {
                    writes.delete_if(
                        &FLOW_SIMULATIONS,
                        &simulation_key(&id, entry.value.0),
                        entry.version,
                    )?;
                }
                Ok((writes, simulation.clone()))
            })
        })
        .await
    }
}
