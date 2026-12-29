use std::cmp::Reverse;

use shared_errors::{CompanionRejection, Error, Result};
use shared_types::companion::{
    COMPANION_AGENT_START_TARGET, COMPANION_FILE_STAGING_TARGET, CompanionActionRecord,
    CompanionCapability, CompanionDevice, CompanionOutcome,
};

use crate::engine::{COMPANION_ACTIONS, COMPANION_DEVICES, RecordKey, WriteSet};
use crate::sql::worker::SqlStore;

const MAX_COMPANION_DEVICES: usize = 16;
const MAX_REFUSED_ACTIONS: usize = 100;
const MAX_PERFORMED_ACTIONS: usize = 1_000;
const MAX_FILE_STAGING_ACTIONS: usize = 100;
const MAX_ACTIONS_PER_WINDOW: usize = 10;
const MAX_FILE_STAGINGS_PER_WINDOW: usize = 60;
const ACTION_WINDOW_MS: i64 = 60_000;
const MAX_AGENT_START_ACTIONS: usize = 20;
const MAX_AGENT_STARTS_PER_WINDOW: usize = 5;
const AGENT_START_WINDOW_MS: i64 = 10 * ACTION_WINDOW_MS;

fn device_key(device: &str) -> RecordKey {
    RecordKey::new().text(device)
}

fn action_key(action: &CompanionActionRecord) -> RecordKey {
    device_key(&action.device).u64(action.sequence)
}

pub fn pair_companion_device(store: &SqlStore, phone: &CompanionDevice) -> Result<CompanionDevice> {
    let key = device_key(&phone.id);
    store.durable().update(|snapshot, writes| {
        let version = snapshot.version(&COMPANION_DEVICES, &key)?;
        let mut paired = phone.clone();
        match snapshot.get(&COMPANION_DEVICES, &key)? {
            Some(held) => paired.capabilities = held.value.capabilities,
            None => {
                let held = snapshot.scan_prefix(&COMPANION_DEVICES, &RecordKey::new())?.len();
                if held >= MAX_COMPANION_DEVICES {
                    return Err(Error::Companion { reason: CompanionRejection::DeviceLimit });
                }
            }
        }
        writes.put_if(&COMPANION_DEVICES, &key, version, &paired)?;
        Ok(paired)
    })
}

pub fn record_companion_activity(store: &SqlStore, device: &str, at_ms: i64) -> Result<()> {
    let key = device_key(device);
    store.durable().update(|snapshot, writes| {
        if let Some(held) = snapshot.get(&COMPANION_DEVICES, &key)? {
            let mut active = held.value;
            active.last_active_ms = Some(at_ms);
            writes.put_if(&COMPANION_DEVICES, &key, held.version, &active)?;
        }
        Ok(())
    })
}

pub fn companion_device(store: &SqlStore, device: &str) -> Result<Option<CompanionDevice>> {
    Ok(store.durable().get(&COMPANION_DEVICES, &device_key(device))?.map(|record| record.value))
}

pub fn list_companion_devices(store: &SqlStore) -> Result<Vec<CompanionDevice>> {
    Ok(store.durable().scan(&COMPANION_DEVICES)?.into_iter().map(|(_, held)| held.value).collect())
}

pub fn set_companion_capabilities(
    store: &SqlStore,
    device: &str,
    capabilities: &[CompanionCapability],
    allowed: bool,
) -> Result<CompanionDevice> {
    let key = device_key(device);
    let paired = store.durable().update(|snapshot, writes| {
        let held = snapshot
            .get(&COMPANION_DEVICES, &key)?
            .ok_or(Error::Companion { reason: CompanionRejection::NotPaired })?;
        let mut paired = held.value;
        if allowed {
            paired.capabilities.extend(capabilities);
        } else {
            paired.capabilities.retain(|held| !capabilities.contains(held));
        }
        writes.put_if(&COMPANION_DEVICES, &key, held.version, &paired)?;
        Ok(paired)
    })?;
    store.publish_companion_rights();
    Ok(paired)
}

pub fn revoke_companion_device(store: &SqlStore, device: &str) -> Result<bool> {
    let key = device_key(device);
    let removed = store.durable().update(|snapshot, writes| {
        let held = snapshot.get(&COMPANION_DEVICES, &key)?;
        if let Some(held) = &held {
            writes.delete_if(&COMPANION_DEVICES, &key, held.version)?;
        }
        Ok(held.is_some())
    })?;
    store.publish_companion_rights();
    Ok(removed)
}

fn stages_one_file(action: &CompanionActionRecord) -> bool {
    action.target.starts_with(COMPANION_FILE_STAGING_TARGET)
}

fn starts_agent(action: &CompanionActionRecord) -> bool {
    action.capability == CompanionCapability::StartAgents
        && action.target.starts_with(COMPANION_AGENT_START_TARGET)
        && !matches!(action.outcome, CompanionOutcome::Failed { .. })
}

pub fn begin_companion_action(
    store: &SqlStore,
    action: &CompanionActionRecord,
) -> Result<CompanionActionRecord> {
    let refused = |reason| Error::Companion { reason };
    let device = device_key(&action.device);
    store.durable().commit_optimistic(|snapshot| {
        let held = snapshot
            .get(&COMPANION_DEVICES, &device)?
            .ok_or_else(|| refused(CompanionRejection::NotPaired))?;
        let logged = snapshot.scan_prefix(&COMPANION_ACTIONS, &device)?;
        let staging = stages_one_file(action);
        let limit = if staging { MAX_FILE_STAGINGS_PER_WINDOW } else { MAX_ACTIONS_PER_WINDOW };
        let recent = logged.iter().filter(|(_, held)| {
            (0..ACTION_WINDOW_MS).contains(&action.at_ms.saturating_sub(held.value.at_ms))
                && stages_one_file(&held.value) == staging
        });
        if recent.count() >= limit {
            return Err(refused(CompanionRejection::ActionLimit));
        }
        let started = logged.iter().filter(|(_, held)| {
            (0..AGENT_START_WINDOW_MS).contains(&action.at_ms.saturating_sub(held.value.at_ms))
                && starts_agent(&held.value)
        });
        if starts_agent(action) && started.count() >= MAX_AGENT_STARTS_PER_WINDOW {
            return Err(refused(CompanionRejection::AgentStartLimit));
        }
        if logged.last().is_some_and(|(_, last)| last.value.sequence >= action.sequence) {
            return Err(refused(CompanionRejection::ActionReplayed));
        }
        let mut phone = held.value;
        let mut begun = action.clone();
        if !phone.capabilities.contains(&action.capability) {
            let code = refused(CompanionRejection::CapabilityMissing).code().to_owned();
            begun.outcome = CompanionOutcome::Failed { code };
        }
        phone.last_active_ms = Some(action.at_ms);
        let mut writes = WriteSet::new();
        writes.put_if(&COMPANION_DEVICES, &device, held.version, &phone)?;
        writes.put(&COMPANION_ACTIONS, &action_key(&begun), &begun)?;
        let (stagings, others): (Vec<_>, Vec<_>) =
            logged.iter().partition(|(_, held)| stages_one_file(&held.value));
        let (starts, others): (Vec<_>, Vec<_>) =
            others.into_iter().partition(|(_, held)| starts_agent(&held.value));
        let (failed, performed): (Vec<_>, Vec<_>) = others
            .into_iter()
            .partition(|(_, held)| matches!(held.value.outcome, CompanionOutcome::Failed { .. }));
        for (kept, limit) in [
            (stagings, MAX_FILE_STAGING_ACTIONS),
            (starts, MAX_AGENT_START_ACTIONS),
            (failed, MAX_REFUSED_ACTIONS),
            (performed, MAX_PERFORMED_ACTIONS),
        ] {
            for (oldest, _) in kept.iter().take((kept.len() + 1).saturating_sub(limit)) {
                writes.delete(&COMPANION_ACTIONS, oldest)?;
            }
        }
        Ok((writes, begun))
    })
}

pub fn finish_companion_action(store: &SqlStore, action: &CompanionActionRecord) -> Result<()> {
    store.durable().commit_optimistic(|_| {
        let mut writes = WriteSet::new();
        writes.put(&COMPANION_ACTIONS, &action_key(action), action)?;
        Ok((writes, ()))
    })
}

pub fn settle_companion_action(
    store: &SqlStore,
    settled: &CompanionActionRecord,
) -> Result<CompanionActionRecord> {
    let key = action_key(settled);
    store.durable().commit_optimistic(|snapshot| {
        let held =
            snapshot.get(&COMPANION_ACTIONS, &key)?.ok_or_else(|| Error::RecordNotFound {
                table: COMPANION_ACTIONS.name(),
                detail: format!("companion action {} not found", settled.sequence),
            })?;
        let mut writes = WriteSet::new();
        if held.value.outcome != CompanionOutcome::Started {
            return Ok((writes, held.value));
        }
        writes.put_if(&COMPANION_ACTIONS, &key, held.version, settled)?;
        Ok((writes, settled.clone()))
    })
}

pub fn list_companion_actions(
    store: &SqlStore,
    device: Option<&str>,
) -> Result<Vec<CompanionActionRecord>> {
    let prefix = device.map_or_else(RecordKey::new, device_key);
    let logged = store.durable().snapshot()?.scan_prefix(&COMPANION_ACTIONS, &prefix)?;
    let mut actions = logged.into_iter().map(|(_, held)| held.value).collect::<Vec<_>>();
    actions.sort_by_key(|action| Reverse(action.at_ms));
    Ok(actions)
}
