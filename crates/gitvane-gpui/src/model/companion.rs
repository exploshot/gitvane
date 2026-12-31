use crate::symbols;
use std::sync::Arc;

use gitvane_core::companion::PairingStage;
use providers::team_document_iroh::{EndpointStatus, RelayMissing};
use shared_errors::Error;
use shared_types::companion::{
    CompanionActionRecord, CompanionCapability, CompanionDevice, CompanionOutcome,
};

use super::managed::{action, row};
use super::times::absolute_label;
use super::{ManagedCommand, ManagedRow};
use crate::copy;
use crate::messages::failure_detail;

const PAIR_ROW_ID: &str = "companion-pair";
const ENDPOINT_ROW_ID: &str = "companion-endpoint";
const DEVICE_ROW_PREFIX: &str = "companion-device-";
const SHOWN_ACTIONS: usize = 20;

pub struct CompanionReadout {
    pub pairing: Option<PairingStage>,
    pub devices: Vec<CompanionDevice>,
    pub endpoint: Option<EndpointStatus>,
    pub registration_failure: Option<Arc<Error>>,
    pub actions: Vec<CompanionActionRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompanionRowKind {
    Pair,
    Device,
    Endpoint,
    Action,
}

pub fn companion_row_kind(row: &ManagedRow) -> CompanionRowKind {
    if row.id == PAIR_ROW_ID {
        CompanionRowKind::Pair
    } else if row.id.starts_with(DEVICE_ROW_PREFIX) {
        CompanionRowKind::Device
    } else if row.id == ENDPOINT_ROW_ID {
        CompanionRowKind::Endpoint
    } else {
        CompanionRowKind::Action
    }
}

fn last_active_line(device: &CompanionDevice) -> String {
    match device.last_active_ms.and_then(absolute_label) {
        Some(at) => copy::labelled(copy::COMPANION_LAST_ACTIVE, at),
        None => copy::labelled(copy::COMPANION_LAST_ACTIVE, copy::COMPANION_NEVER),
    }
}

pub fn companion_history(device: &CompanionDevice) -> String {
    absolute_label(device.paired_at_ms)
        .map(|at| copy::labelled(copy::COMPANION_PAIRED, at))
        .into_iter()
        .chain([last_active_line(device)])
        .collect::<Vec<_>>()
        .join(symbols::DOT_SEPARATOR)
}

fn device_row(device: &CompanionDevice) -> ManagedRow {
    let count =
        copy::companion_permission_count(device.capabilities.len(), CompanionCapability::ALL.len());
    ManagedRow {
        hint: Some(last_active_line(device)),
        ..row(
            format!("{DEVICE_ROW_PREFIX}{}", device.id),
            &device.name,
            count,
            vec![action(
                copy::COMPANION_MANAGE,
                ManagedCommand::ManageCompanion(Box::new(device.clone())),
            )],
            &copy::ABOUT_ROW_PHONE,
        )
    }
}

fn pairing_row(
    pairing: Option<&PairingStage>,
    paired: bool,
    endpoint: Option<&EndpointStatus>,
) -> ManagedRow {
    let command = match pairing {
        Some(pairing) => ManagedCommand::ShowCompanionPairing(Box::new(pairing.clone())),
        None => ManagedCommand::PairCompanion,
    };
    let title = match pairing {
        Some(PairingStage::Confirm(_)) => copy::COMPANION_CONFIRM_TITLE,
        _ if paired => copy::COMPANION_PAIR_TITLE,
        _ => copy::COMPANION_NONE_TITLE,
    };
    let ((state, about), label) = match pairing {
        Some(PairingStage::Confirm(_)) => (
            (copy::COMPANION_REVIEW_HINT.as_str(), &copy::ABOUT_ROW_PAIR_PHONE),
            copy::COMPANION_REVIEW.as_str(),
        ),
        _ => (reach(endpoint), copy::COMPANION_PAIR.as_str()),
    };
    row(PAIR_ROW_ID, title, state, vec![action(label, command)], about)
}

fn reach(endpoint: Option<&EndpointStatus>) -> (&'static str, &'static copy::About) {
    let Some(endpoint) = endpoint else {
        return (copy::COMPANION_STATE_NO_RELAY.as_str(), &copy::ABOUT_REACH_NO_RELAY);
    };
    match (endpoint.relays.as_slice(), &endpoint.relay_missing) {
        ([], Some(RelayMissing::NotOffered)) => {
            (copy::COMPANION_STATE_NOT_OFFERED.as_str(), &copy::ABOUT_REACH_NOT_OFFERED)
        }
        ([], Some(RelayMissing::Unreachable)) => {
            (copy::COMPANION_STATE_UNREACHABLE.as_str(), &copy::ABOUT_REACH_UNREACHABLE)
        }
        ([], None) => (copy::COMPANION_STATE_NO_RELAY.as_str(), &copy::ABOUT_REACH_NO_RELAY),
        (relays, _) if relays.iter().any(|(_, connected)| *connected) => {
            (copy::COMPANION_STATE_RELAY.as_str(), &copy::ABOUT_REACH_RELAY)
        }
        _ => (copy::COMPANION_STATE_RELAY_DOWN.as_str(), &copy::ABOUT_REACH_RELAY_DOWN),
    }
}

fn detail_row(label: &str, value: String, line: &'static str) -> ManagedRow {
    let copied =
        action(copy::COMPANION_COPY.as_str(), ManagedCommand::CopyText(value.clone(), line));
    row(
        format!("{ENDPOINT_ROW_ID}-{label}"),
        label,
        value,
        vec![copied],
        &copy::ABOUT_ROW_PHONE_ADDRESSES,
    )
}

fn fingerprint_detail_row(fingerprint: &str) -> ManagedRow {
    let copied = action(
        copy::COMPANION_COPY.as_str(),
        ManagedCommand::CopyText(fingerprint.to_owned(), copy::COPIED_FINGERPRINT.as_str()),
    );
    row(
        format!("{ENDPOINT_ROW_ID}-{}", copy::COMPANION_FINGERPRINT),
        copy::COMPANION_FINGERPRINT,
        copy::companion_fingerprint_label(fingerprint),
        vec![copied],
        &copy::ABOUT_ROW_PHONE_FINGERPRINT,
    )
}

fn relay_detail_row(relays: &[(String, bool)]) -> ManagedRow {
    let id = format!("{ENDPOINT_ROW_ID}-{}", copy::COMPANION_RELAY);
    if relays.is_empty() {
        return row(
            id,
            copy::COMPANION_RELAY,
            copy::COMPANION_NO_RELAY.as_str(),
            Vec::new(),
            &copy::ABOUT_ROW_PHONE_RELAY,
        );
    }
    let shown = relays.iter().map(|(url, connected)| copy::companion_relay(url, *connected));
    let raw = relays.iter().map(|(url, _)| url.as_str()).collect::<Vec<_>>();
    let copied = ManagedCommand::CopyText(
        raw.join(copy::COMPANION_LIST_SEPARATOR),
        copy::COPIED_RELAY.as_str(),
    );
    row(
        id,
        copy::COMPANION_RELAY,
        shown.collect::<Vec<_>>().join(copy::COMPANION_LIST_SEPARATOR),
        vec![action(copy::COMPANION_COPY.as_str(), copied)],
        &copy::ABOUT_ROW_PHONE_RELAY,
    )
}

fn endpoint_details(endpoint: &EndpointStatus) -> Vec<ManagedRow> {
    let addresses = endpoint.addresses.iter().map(ToString::to_string).collect::<Vec<_>>();
    vec![
        fingerprint_detail_row(&endpoint.fingerprint),
        detail_row(
            copy::COMPANION_ADDRESSES.as_str(),
            addresses.join(copy::COMPANION_LIST_SEPARATOR),
            copy::COPIED_ADDRESSES.as_str(),
        ),
        relay_detail_row(&endpoint.relays),
    ]
}

fn endpoint_row(endpoint: Option<&EndpointStatus>, failure: Option<&Error>) -> ManagedRow {
    let Some(endpoint) = endpoint else {
        return row(
            ENDPOINT_ROW_ID,
            copy::COMPANION_ENDPOINT_TITLE,
            copy::COMPANION_STATE_OFF.as_str(),
            Vec::new(),
            &copy::ABOUT_REACH_OFF,
        );
    };
    let details = action(
        copy::COMPANION_DETAILS,
        ManagedCommand::ShowCompanionDetails(endpoint_details(endpoint)),
    );
    ManagedRow {
        failure: failure
            .map(|error| (copy::COMPANION_NOT_REGISTERED.as_str(), failure_detail(error))),
        ..row(
            ENDPOINT_ROW_ID,
            copy::COMPANION_ENDPOINT_TITLE,
            reach(Some(endpoint)).0,
            vec![details],
            reach(Some(endpoint)).1,
        )
    }
}

pub fn companion_action_line(action: &CompanionActionRecord) -> String {
    let outcome = match &action.outcome {
        CompanionOutcome::Started => copy::COMPANION_ACTION_STARTED.to_owned(),
        CompanionOutcome::Done
        | CompanionOutcome::Noted { .. }
        | CompanionOutcome::RunStarted { .. }
        | CompanionOutcome::FlowStarted { .. } => copy::COMPANION_ACTION_DONE.to_owned(),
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
        format!("companion-action-{}-{}", action.device, action.sequence),
        copy::companion_action_title(action.capability, action.approve),
        companion_action_line(action),
        Vec::new(),
        &copy::ABOUT_ROW_PHONE_ACTION,
    )
}

pub fn companion_rows(readout: &CompanionReadout) -> Vec<ManagedRow> {
    let pairing = pairing_row(
        readout.pairing.as_ref(),
        !readout.devices.is_empty(),
        readout.endpoint.as_ref(),
    );
    std::iter::once(pairing)
        .chain(readout.devices.iter().map(device_row))
        .chain([endpoint_row(readout.endpoint.as_ref(), readout.registration_failure.as_deref())])
        .chain(readout.actions.iter().take(SHOWN_ACTIONS).map(action_row))
        .collect()
}
