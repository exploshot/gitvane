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
const PAIR_STEP_ROW_ID: &str = "companion-pair-step";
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

pub fn companion_identity(device: &CompanionDevice) -> String {
    std::iter::once(fingerprint_line(&device.fingerprint))
        .chain(
            absolute_label(device.paired_at_ms)
                .map(|at| copy::labelled(copy::COMPANION_PAIRED, at)),
        )
        .collect::<Vec<_>>()
        .join(copy::COMPANION_SUMMARY_SEPARATOR)
}

fn device_row(device: &CompanionDevice) -> ManagedRow {
    let active = match device.last_active_ms.and_then(absolute_label) {
        Some(at) => copy::labelled(copy::COMPANION_LAST_ACTIVE, at),
        None => copy::COMPANION_NOT_ACTIVE.to_owned(),
    };
    let count =
        copy::companion_permission_count(device.capabilities.len(), CompanionCapability::ALL.len());
    row(
        format!("{DEVICE_ROW_PREFIX}{}", device.id),
        &device.name,
        [active, count].join(copy::COMPANION_SUMMARY_SEPARATOR),
        vec![action(
            copy::COMPANION_MANAGE,
            ManagedCommand::ManageCompanion(Box::new(device.clone())),
        )],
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
        PAIR_STEP_ROW_ID,
        copy::COMPANION_CONFIRM_TITLE,
        lines.join(copy::ENGINE_DETAIL_SEPARATOR),
        vec![
            ManagedAction { primary: true, ..settle(copy::COMPANION_CONFIRM, true) },
            settle(copy::COMPANION_DECLINE, false),
        ],
    )
}

fn pairing_step(pairing: &PairingStage) -> Result<ManagedRow> {
    Ok(match pairing {
        PairingStage::Confirm(phone) => confirm_row(phone),
        PairingStage::Scan(link) => ManagedRow {
            code: Some(Arc::new(pairing_code(link)?)),
            ..row(
                PAIR_STEP_ROW_ID,
                copy::COMPANION_SCAN_TITLE,
                copy::COMPANION_SCAN_HINT,
                vec![action(copy::COMPANION_PAIR_AGAIN, ManagedCommand::PairCompanion)],
            )
        },
    })
}

fn pairing_row(pairing: Option<&PairingStage>, paired: bool) -> Result<ManagedRow> {
    let command = match pairing {
        Some(pairing) => ManagedCommand::ShowCompanionPairing(Box::new(pairing_step(pairing)?)),
        None => ManagedCommand::PairCompanion,
    };
    let title = match pairing {
        Some(PairingStage::Confirm(_)) => copy::COMPANION_CONFIRM_TITLE,
        _ if paired => copy::COMPANION_PAIR_TITLE,
        _ => copy::COMPANION_NONE_TITLE,
    };
    let (hint, label) = match pairing {
        Some(PairingStage::Confirm(_)) => (copy::COMPANION_REVIEW_HINT, copy::COMPANION_REVIEW),
        _ => (copy::COMPANION_PAIR_HINT, copy::COMPANION_PAIR),
    };
    Ok(row(PAIR_ROW_ID, title, hint, vec![action(label, command)]))
}

fn reach_line(endpoint: &EndpointStatus) -> &'static str {
    match (endpoint.relays.as_slice(), &endpoint.relay_missing) {
        ([], Some(RelayMissing::NotOffered)) => copy::COMPANION_REACH_NOT_OFFERED,
        ([], Some(RelayMissing::Unreachable)) => copy::COMPANION_REACH_UNREACHABLE,
        ([], None) => copy::COMPANION_REACH_NO_RELAY,
        (relays, _) if relays.iter().any(|(_, connected)| *connected) => {
            copy::COMPANION_REACH_RELAY
        }
        _ => copy::COMPANION_REACH_RELAY_DOWN,
    }
}

fn detail_row(label: &str, value: String) -> ManagedRow {
    let copied = action(copy::COMPANION_COPY, ManagedCommand::CopyText(value.clone()));
    row(format!("{ENDPOINT_ROW_ID}-{label}"), label, value, vec![copied])
}

fn endpoint_details(endpoint: &EndpointStatus) -> Vec<ManagedRow> {
    let addresses = endpoint.addresses.iter().map(ToString::to_string).collect::<Vec<_>>();
    let relays = endpoint
        .relays
        .iter()
        .map(|(url, connected)| copy::companion_relay(url, *connected))
        .collect::<Vec<_>>();
    let relays = if relays.is_empty() {
        copy::COMPANION_NO_RELAY.to_owned()
    } else {
        relays.join(copy::COMPANION_LIST_SEPARATOR)
    };
    vec![
        detail_row(copy::COMPANION_FINGERPRINT, endpoint.fingerprint.clone()),
        detail_row(copy::COMPANION_ADDRESSES, addresses.join(copy::COMPANION_LIST_SEPARATOR)),
        detail_row(copy::COMPANION_RELAY, relays),
    ]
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
    let details = action(
        copy::COMPANION_DETAILS,
        ManagedCommand::ShowCompanionDetails(endpoint_details(endpoint)),
    );
    ManagedRow {
        failure: failure.map(|error| (copy::COMPANION_NOT_REGISTERED, failure_detail(error))),
        ..row(ENDPOINT_ROW_ID, copy::COMPANION_ENDPOINT_TITLE, reach_line(endpoint), vec![details])
    }
}

pub fn companion_action_line(action: &CompanionActionRecord) -> String {
    let outcome = match &action.outcome {
        CompanionOutcome::Started => copy::COMPANION_ACTION_STARTED.to_owned(),
        CompanionOutcome::Done | CompanionOutcome::Noted { .. } => {
            copy::COMPANION_ACTION_DONE.to_owned()
        }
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
    let pairing = pairing_row(readout.pairing.as_ref(), !readout.devices.is_empty())?;
    Ok(std::iter::once(pairing)
        .chain(readout.devices.iter().map(device_row))
        .chain([endpoint_row(readout.endpoint.as_ref(), readout.registration_failure.as_deref())])
        .chain(readout.actions.iter().take(SHOWN_ACTIONS).map(action_row))
        .collect())
}
