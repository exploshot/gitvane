use std::ffi::OsStr;
use std::path::Path;

use chrono::DateTime;
use shared_errors::{Error, Result};
use shared_types::remote_consent::{RemoteDeploymentConsentGrant, RemoteDeploymentConsentList};
use shared_types::{FetchOutcome, PushOutcome};

use super::managed::{action, row, unavailable_action};
use super::times::local_label;
use super::{ManagedCommand, ManagedRow, RepositoryData};
use crate::copy;

const CONSENT_ROW_PREFIX: &str = "engine-consent-";
const REMOTE_ROW_PREFIX: &str = "engine-remote-";
const UPDATE_ROW_PREFIX: &str = "engine-update-";
pub(super) const REPOSITORY_ROW_ID: &str = "engine-repository";
const PATH_ROW_ID: &str = "engine-path";
pub(super) const BRANCH_ROW_ID: &str = "engine-branch";

fn consent_detail(grant: &RemoteDeploymentConsentGrant) -> Result<String> {
    let granted = DateTime::from_timestamp(grant.granted_at_unix_seconds, 0).ok_or_else(|| {
        Error::Validation {
            reason: format!("{}: {}", copy::REPO_SETTINGS_GRANT_TIMESTAMP_INVALID, grant.host),
        }
    })?;
    let versions = grant
        .artifacts
        .iter()
        .map(|artifact| artifact.binary_version.as_str())
        .collect::<Vec<_>>()
        .join(copy::ENGINE_VERSION_SEPARATOR);
    let lines = [
        grant
            .proxy_jump
            .as_ref()
            .map(|jump| format!("{}: {jump}", copy::ENGINE_CONSENT_PROXY_JUMP)),
        grant
            .proxy_command
            .as_ref()
            .map(|command| format!("{}: {command}", copy::ENGINE_CONSENT_PROXY_COMMAND)),
        Some(format!("{}: {}", copy::ENGINE_CONSENT_GRANTED, local_label(granted))),
        Some(versions)
            .filter(|versions| !versions.is_empty())
            .map(|versions| format!("{}: {versions}", copy::ENGINE_CONSENT_BUILD)),
    ];
    Ok(lines.into_iter().flatten().collect::<Vec<_>>().join(copy::ENGINE_DETAIL_SEPARATOR))
}

fn consent_rows(grants: &RemoteDeploymentConsentList) -> Result<Vec<ManagedRow>> {
    if grants.grants.is_empty() {
        return Ok(vec![row(
            format!("{CONSENT_ROW_PREFIX}empty"),
            copy::ENGINE_CONSENT_EMPTY,
            copy::ENGINE_CONSENT_EMPTY_HINT,
            Vec::new(),
        )]);
    }
    grants
        .grants
        .iter()
        .map(|grant| {
            let key = grant.consent_key();
            let destination =
                copy::consent_destination(grant.user.as_deref(), &grant.host, grant.port);
            Ok(row(
                format!("{CONSENT_ROW_PREFIX}{key}"),
                destination.clone(),
                consent_detail(grant)?,
                vec![action(
                    copy::ACTION_REVOKE,
                    ManagedCommand::BeginRevokeConsent { key, destination },
                )],
            ))
        })
        .collect()
}

fn repository_rows(path: &Path, data: &RepositoryData) -> Vec<ManagedRow> {
    let name = path.file_name().and_then(OsStr::to_str).map(str::to_owned);
    let branch = data.current_branch();
    let branch_label = branch.map(str::to_owned);
    let mut rows = vec![
        row(REPOSITORY_ROW_ID, copy::ENGINE_REPOSITORY, &name, Vec::new()),
        row(PATH_ROW_ID, copy::ENGINE_PATH, path.display().to_string(), Vec::new()),
        row(BRANCH_ROW_ID, copy::ENGINE_BRANCH, &branch_label, Vec::new()),
    ];
    if data.remotes.is_empty() {
        rows.push(row(
            format!("{REMOTE_ROW_PREFIX}empty"),
            copy::ENGINE_NO_REMOTES,
            copy::ENGINE_NO_REMOTES_HINT,
            Vec::new(),
        ));
    }
    rows.extend(data.remotes.iter().map(|remote| {
        let fetch = action(copy::COMMAND_FETCH, ManagedCommand::Fetch(remote.name.clone()));
        let push = action(copy::COMMAND_PUSH, ManagedCommand::Push(remote.name.clone()));
        let push = match branch {
            Some(_) => push,
            None => unavailable_action(
                copy::COMMAND_PUSH,
                ManagedCommand::Push(remote.name.clone()),
                copy::ENGINE_PUSH_DETACHED_HINT,
            ),
        };
        let detail = match branch {
            Some(_) => remote.sanitized_url.clone(),
            None => [remote.sanitized_url.as_str(), copy::ENGINE_PUSH_DETACHED_HINT]
                .join(copy::ENGINE_DETAIL_SEPARATOR),
        };
        row(format!("{REMOTE_ROW_PREFIX}{}", remote.name), &remote.name, detail, vec![fetch, push])
    }));
    rows
}

pub fn engine_rows(
    grants: Option<&RemoteDeploymentConsentList>,
    repository: Option<(&Path, &RepositoryData)>,
) -> Result<Vec<ManagedRow>> {
    let mut rows = match grants {
        Some(grants) => consent_rows(grants)?,
        None => vec![row(
            format!("{CONSENT_ROW_PREFIX}unavailable"),
            copy::ENGINE_REMOTE_UNAVAILABLE,
            copy::ENGINE_REMOTE_UNAVAILABLE_HINT,
            Vec::new(),
        )],
    };
    match repository {
        Some((path, data)) => rows.extend(repository_rows(path, data)),
        None => rows.push(row(
            format!("{REMOTE_ROW_PREFIX}none"),
            copy::ENGINE_NO_REPOSITORY,
            copy::ENGINE_NO_REPOSITORY_HINT,
            Vec::new(),
        )),
    }
    Ok(rows)
}

pub fn fetch_outcome_rows(outcome: &FetchOutcome) -> Vec<ManagedRow> {
    let mut rows = vec![row(
        format!("{UPDATE_ROW_PREFIX}remote"),
        copy::ENGINE_FETCHED,
        &outcome.remote_name,
        Vec::new(),
    )];
    rows.extend(outcome.updates.iter().map(|update| {
        row(
            format!("{UPDATE_ROW_PREFIX}{}", update.ref_name),
            &update.ref_name,
            copy::arrow(&update.old_oid, &update.new_oid),
            Vec::new(),
        )
    }));
    rows
}

pub fn push_outcome_rows(outcome: &PushOutcome) -> Vec<ManagedRow> {
    vec![
        row(
            format!("{UPDATE_ROW_PREFIX}pushed"),
            copy::ENGINE_PUSHED,
            copy::arrow(&outcome.branch_name, &outcome.remote_name),
            Vec::new(),
        ),
        row(
            format!("{UPDATE_ROW_PREFIX}local"),
            copy::ENGINE_LOCAL_OID,
            &outcome.local_oid,
            Vec::new(),
        ),
        row(
            format!("{UPDATE_ROW_PREFIX}advertised"),
            copy::ENGINE_ADVERTISED_OID,
            &outcome.advertised_remote_oid,
            Vec::new(),
        ),
        row(
            format!("{UPDATE_ROW_PREFIX}remote-oid"),
            copy::ENGINE_REMOTE_OID,
            &outcome.remote_oid,
            Vec::new(),
        ),
    ]
}
