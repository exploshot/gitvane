use std::sync::Arc;

use gitvane_core::companion::{PairingStage, pairing_code};
use providers::team_document_iroh::{EndpointStatus, RelayMissing};
use shared_errors::{Error, Result};
use shared_types::companion::{
    CompanionActionRecord, CompanionCapability, CompanionDevice, CompanionOutcome,
};

use super::managed::{action, row};
use super::times::absolute_label;
use super::{ManagedAction, ManagedCommand, ManagedRow};
use crate::copy;
use crate::messages::failure_detail;

const PAIR_ROW_ID: &str = "companion-pair";
const ENDPOINT_ROW_ID: &str = "companion-endpoint";
const DEVICE_ROW_PREFIX: &str = "companion-device-";
const ACTION_ROW_PREFIX: &str = "companion-action-";
const SHOWN_ACTIONS: usize = 20;

pub struct CompanionReadout {
    pub pairing: Option<PairingStage>,
    pub devices: Vec<CompanionDevice>,
    pub endpoint: Option<EndpointStatus>,
    pub registration_failure: Option<Arc<Error>>,
    pub actions: Vec<CompanionActionRecord>,
}

fn fingerprint_line(fingerprint: &str) -> String {
    copy::labelled(copy::COMPANION_FINGERPRINT, fingerprint)
}

fn device_row(device: &CompanionDevice) -> ManagedRow {
    let time = |label: &str, at: i64| absolute_label(at).map(|at| copy::labelled(label, at));
    let lines = std::iter::once(fingerprint_line(&device.fingerprint))
        .chain(time(copy::COMPANION_PAIRED, device.paired_at_ms))
        .chain(device.last_active_ms.and_then(|at| time(copy::COMPANION_LAST_ACTIVE, at)))
        .chain([copy::companion_rights(&device.capabilities)]);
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
            name: copy::companion_subject(&device.name, &device.fingerprint),
        },
    ));
    row(
        format!("{DEVICE_ROW_PREFIX}{}", device.id),
        &device.name,
        lines.collect::<Vec<_>>().join(copy::ENGINE_DETAIL_SEPARATOR),
        actions,
    )
}

fn confirm_row(phone: &CompanionDevice) -> ManagedRow {
    let settle = |label: &str, confirmed: bool| {
        action(label, ManagedCommand::SettleCompanion { device: phone.id.clone(), confirmed })
    };
    let lines = [
        fingerprint_line(&phone.fingerprint),
        copy::labelled(copy::COMPANION_GIVEN_NAME, &phone.name),
        copy::COMPANION_CONFIRM_HINT.to_owned(),
    ];
    row(
        PAIR_ROW_ID,
        copy::COMPANION_CONFIRM_TITLE,
        lines.join(copy::ENGINE_DETAIL_SEPARATOR),
        vec![
            ManagedAction { primary: true, ..settle(copy::COMPANION_CONFIRM, true) },
            settle(copy::COMPANION_DECLINE, false),
        ],
    )
}

fn pairing_row(pairing: Option<&PairingStage>) -> Result<ManagedRow> {
    let pair = |label: &str| vec![action(label, ManagedCommand::PairCompanion)];
    Ok(match pairing {
        Some(PairingStage::Confirm(phone)) => confirm_row(phone),
        Some(PairingStage::Scan(link)) => ManagedRow {
            code: Some(Arc::new(pairing_code(link)?)),
            ..row(
                PAIR_ROW_ID,
                copy::COMPANION_SCAN_TITLE,
                copy::COMPANION_SCAN_HINT,
                pair(copy::COMPANION_PAIR_AGAIN),
            )
        },
        None => row(
            PAIR_ROW_ID,
            copy::COMPANION_PAIR_TITLE,
            copy::COMPANION_PAIR_HINT,
            pair(copy::COMPANION_PAIR),
        ),
    })
}

fn endpoint_row(endpoint: Option<&EndpointStatus>, failure: Option<&Error>) -> ManagedRow {
    let Some(endpoint) = endpoint else {
        return row(
            ENDPOINT_ROW_ID,
            copy::COMPANION_ENDPOINT_TITLE,
            copy::COMPANION_ENDPOINT_OFF,
            Vec::new(),
        );
    };
    let addresses = endpoint.addresses.iter().map(ToString::to_string).collect::<Vec<_>>();
    let relays = match endpoint.relays.as_slice() {
        [] => match endpoint.relay_missing {
            Some(RelayMissing::NotOffered) => copy::COMPANION_RELAY_NOT_OFFERED,
            Some(RelayMissing::Unreachable) => copy::COMPANION_RELAY_UNREACHABLE,
            None => copy::COMPANION_NO_RELAY,
        }
        .to_owned(),
        relays => relays
            .iter()
            .map(|(url, connected)| copy::companion_relay(url, *connected))
            .collect::<Vec<_>>()
            .join(copy::COMPANION_LIST_SEPARATOR),
    };
    let lines = [
        fingerprint_line(&endpoint.fingerprint),
        copy::labelled(copy::COMPANION_ADDRESSES, addresses.join(copy::COMPANION_LIST_SEPARATOR)),
        copy::labelled(copy::COMPANION_RELAY, relays),
    ];
    let failure =
        failure.map(|error| copy::labelled(copy::COMPANION_NOT_REGISTERED, failure_detail(error)));
    row(
        ENDPOINT_ROW_ID,
        copy::COMPANION_ENDPOINT_TITLE,
        lines.into_iter().chain(failure).collect::<Vec<_>>().join(copy::ENGINE_DETAIL_SEPARATOR),
        Vec::new(),
    )
}

pub fn companion_action_line(action: &CompanionActionRecord) -> String {
    let outcome = match &action.outcome {
        CompanionOutcome::Started => copy::COMPANION_ACTION_STARTED.to_owned(),
        CompanionOutcome::Done => copy::COMPANION_ACTION_DONE.to_owned(),
        CompanionOutcome::Failed { code } => copy::labelled(copy::COMPANION_ACTION_FAILED, code),
    };
    [copy::companion_subject(&action.name, &action.fingerprint), action.target.clone(), outcome]
        .into_iter()
        .chain(absolute_label(action.at_ms))
        .collect::<Vec<_>>()
        .join(copy::ENGINE_DETAIL_SEPARATOR)
}

fn action_row(action: &CompanionActionRecord) -> ManagedRow {
    row(
        format!("{ACTION_ROW_PREFIX}{}-{}", action.device, action.sequence),
        copy::companion_action_title(action.capability, action.approve),
        companion_action_line(action),
        Vec::new(),
    )
}

pub fn companion_rows(readout: &CompanionReadout) -> Result<Vec<ManagedRow>> {
    Ok(std::iter::once(pairing_row(readout.pairing.as_ref())?)
        .chain(readout.devices.iter().map(device_row))
        .chain([endpoint_row(readout.endpoint.as_ref(), readout.registration_failure.as_deref())])
        .chain(readout.actions.iter().take(SHOWN_ACTIONS).map(action_row))
        .collect())
}
