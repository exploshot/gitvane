use std::cmp::Reverse;

use shared_errors::{CompanionRejection, Error, Result};
use shared_types::companion::{CompanionActionRecord, CompanionCapability, CompanionDevice};

use crate::engine::{COMPANION_ACTIONS, COMPANION_DEVICES, RecordKey, WriteSet};
use crate::sql::worker::SqlStore;

const MAX_COMPANION_DEVICES: usize = 16;
const MAX_ACTIONS_PER_DEVICE: usize = 100;

fn device_key(device: &str) -> RecordKey {
    RecordKey::new().text(device)
}

fn action_key(action: &CompanionActionRecord) -> RecordKey {
    device_key(&action.device).u64(action.sequence)
}

pub fn pair_companion_device(store: &SqlStore, phone: &CompanionDevice) -> Result<CompanionDevice> {
    let key = device_key(&phone.id);
    store.durable().commit_optimistic(|snapshot| {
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
        let mut writes = WriteSet::new();
        writes.put_if(&COMPANION_DEVICES, &key, version, &paired)?;
        Ok((writes, paired))
    })
}

pub fn record_companion_activity(store: &SqlStore, device: &str, at_ms: i64) -> Result<()> {
    let key = device_key(device);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        if let Some(held) = snapshot.get(&COMPANION_DEVICES, &key)? {
            let mut active = held.value;
            active.last_active_ms = Some(at_ms);
            writes.put_if(&COMPANION_DEVICES, &key, held.version, &active)?;
        }
        Ok((writes, ()))
    })
}

pub fn companion_device(store: &SqlStore, device: &str) -> Result<Option<CompanionDevice>> {
    Ok(store.durable().get(&COMPANION_DEVICES, &device_key(device))?.map(|record| record.value))
}

pub fn list_companion_devices(store: &SqlStore) -> Result<Vec<CompanionDevice>> {
    Ok(store.durable().scan(&COMPANION_DEVICES)?.into_iter().map(|(_, held)| held.value).collect())
}

pub fn set_companion_capability(
    store: &SqlStore,
    device: &str,
    capability: CompanionCapability,
    allowed: bool,
) -> Result<CompanionDevice> {
    let key = device_key(device);
    store.durable().commit_optimistic(|snapshot| {
        let held = snapshot
            .get(&COMPANION_DEVICES, &key)?
            .ok_or(Error::Companion { reason: CompanionRejection::NotPaired })?;
        let mut paired = held.value;
        if allowed {
            paired.capabilities.insert(capability);
        } else {
            paired.capabilities.remove(&capability);
        }
        let mut writes = WriteSet::new();
        writes.put_if(&COMPANION_DEVICES, &key, held.version, &paired)?;
        Ok((writes, paired))
    })
}

pub fn revoke_companion_device(store: &SqlStore, device: &str) -> Result<bool> {
    let key = device_key(device);
    store.durable().commit_optimistic(|snapshot| {
        let held = snapshot.get(&COMPANION_DEVICES, &key)?;
        let mut writes = WriteSet::new();
        if let Some(held) = &held {
            writes.delete_if(&COMPANION_DEVICES, &key, held.version)?;
        }
        Ok((writes, held.is_some()))
    })
}

pub fn begin_companion_action(store: &SqlStore, action: &CompanionActionRecord) -> Result<()> {
    let refused = |reason| Error::Companion { reason };
    let device = device_key(&action.device);
    store.durable().commit_optimistic(|snapshot| {
        let held = snapshot
            .get(&COMPANION_DEVICES, &device)?
            .ok_or_else(|| refused(CompanionRejection::NotPaired))?;
        let mut phone = held.value;
        if !phone.capabilities.contains(&action.capability) {
            return Err(refused(CompanionRejection::CapabilityMissing));
        }
        let logged = snapshot.scan_prefix(&COMPANION_ACTIONS, &device)?;
        if logged.last().is_some_and(|(_, last)| last.value.sequence >= action.sequence) {
            return Err(refused(CompanionRejection::ActionReplayed));
        }
        phone.last_active_ms = Some(action.at_ms);
        let mut writes = WriteSet::new();
        writes.put_if(&COMPANION_DEVICES, &device, held.version, &phone)?;
        writes.put(&COMPANION_ACTIONS, &action_key(action), action)?;
        let surplus = (logged.len() + 1).saturating_sub(MAX_ACTIONS_PER_DEVICE);
        for (oldest, _) in logged.iter().take(surplus) {
            writes.delete(&COMPANION_ACTIONS, oldest)?;
        }
        Ok((writes, ()))
    })
}

pub fn finish_companion_action(store: &SqlStore, action: &CompanionActionRecord) -> Result<()> {
    store.durable().commit_optimistic(|_| {
        let mut writes = WriteSet::new();
        writes.put(&COMPANION_ACTIONS, &action_key(action), action)?;
        Ok((writes, ()))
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
