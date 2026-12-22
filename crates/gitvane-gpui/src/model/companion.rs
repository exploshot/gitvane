use std::sync::Arc;

use gitvane_core::companion::pairing_code;
use shared_errors::Result;
use shared_types::companion::{CompanionCapability, CompanionDevice, PairingLink};

use super::managed::{action, row};
use super::times::absolute_label;
use super::{ManagedCommand, ManagedRow};
use crate::copy;

const PAIR_ROW_ID: &str = "companion-pair";
const DEVICE_ROW_PREFIX: &str = "companion-device-";

fn device_row(device: &CompanionDevice) -> ManagedRow {
    let paired = absolute_label(device.paired_at_ms)
        .map(|label| copy::labelled(copy::COMPANION_PAIRED, label));
    let lines = paired.into_iter().chain([copy::companion_rights(&device.capabilities)]);
    let mut actions = CompanionCapability::ALL
        .into_iter()
        .map(|capability| {
            let held = device.capabilities.contains(&capability);
            action(
                copy::companion_action(capability, held),
                ManagedCommand::AllowCompanion {
                    device: device.id.clone(),
                    capability,
                    allowed: !held,
                },
            )
        })
        .collect::<Vec<_>>();
    actions.push(action(
        copy::ACTION_REVOKE,
        ManagedCommand::BeginRevokeCompanion {
            device: device.id.clone(),
            name: device.name.clone(),
        },
    ));
    row(
        format!("{DEVICE_ROW_PREFIX}{}", device.id),
        &device.name,
        lines.collect::<Vec<_>>().join(copy::ENGINE_DETAIL_SEPARATOR),
        actions,
    )
}

pub fn companion_rows(
    pairing: Option<&PairingLink>,
    devices: &[CompanionDevice],
) -> Result<Vec<ManagedRow>> {
    let code = pairing.map(pairing_code).transpose()?.map(Arc::new);
    let (title, hint, label) = match code {
        Some(_) => {
            (copy::COMPANION_SCAN_TITLE, copy::COMPANION_SCAN_HINT, copy::COMPANION_PAIR_AGAIN)
        }
        None => (copy::COMPANION_PAIR_TITLE, copy::COMPANION_PAIR_HINT, copy::COMPANION_PAIR),
    };
    let pair = action(label, ManagedCommand::PairCompanion);
    let first = ManagedRow { code, ..row(PAIR_ROW_ID, title, hint, vec![pair]) };
    Ok(std::iter::once(first).chain(devices.iter().map(device_row)).collect())
}
