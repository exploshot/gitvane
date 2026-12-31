use crate::symbols;
use std::ffi::OsStr;
use std::path::Path;

use shared_types::remote_consent::{RemoteDeploymentConsentGrant, RemoteDeploymentConsentList};
use shared_types::{FetchOutcome, PushOutcome};

use super::managed::{action, row, unavailable_action};
use super::times::grant_time_label;
use super::{ManagedCommand, ManagedRow, RepositoryData};
use crate::copy;

const CONSENT_ROW_PREFIX: &str = "engine-consent-";
const REMOTE_ROW_PREFIX: &str = "engine-remote-";
const UPDATE_ROW_PREFIX: &str = "engine-update-";
const REPOSITORY_ROW_ID: &str = "engine-repository";
const PATH_ROW_ID: &str = "engine-path";
const BRANCH_ROW_ID: &str = "engine-branch";

fn consent_row(grant: &RemoteDeploymentConsentGrant) -> ManagedRow {
    let key = grant.consent_key();
    let destination = copy::consent_destination(grant.user.as_deref(), &grant.host, grant.port);
    let (granted, failure) = match grant_time_label(grant.granted_at_unix_seconds, &grant.host) {
        Ok(label) => (Some(copy::labelled(copy::ENGINE_CONSENT_GRANTED.as_str(), label)), None),
        Err(error) => {
            (None, Some((copy::REPO_SETTINGS_GRANT_TIMESTAMP_INVALID.as_str(), error.to_string())))
        }
    };
    let versions = grant
        .artifacts
        .iter()
        .map(|artifact| artifact.binary_version.as_str())
        .collect::<Vec<_>>()
        .join(symbols::LIST_SEPARATOR);
    let lines = [
        grant
            .proxy_jump
            .as_ref()
            .map(|jump| copy::labelled(copy::ENGINE_CONSENT_PROXY_JUMP.as_str(), jump)),
        grant
            .proxy_command
            .as_ref()
            .map(|command| copy::labelled(copy::ENGINE_CONSENT_PROXY_COMMAND.as_str(), command)),
        granted,
        Some(versions)
            .filter(|versions| !versions.is_empty())
            .map(|versions| copy::labelled(copy::ENGINE_CONSENT_BUILD.as_str(), versions)),
    ];
    ManagedRow {
        failure,
        ..row(
            format!("{CONSENT_ROW_PREFIX}{key}"),
            destination.clone(),
            lines.into_iter().flatten().collect::<Vec<_>>().join(copy::ENGINE_DETAIL_SEPARATOR),
            vec![action(
                copy::ACTION_REVOKE.as_str(),
                ManagedCommand::BeginRevokeConsent { key, destination },
            )],
            &copy::ABOUT_ROW_CONSENT,
        )
    }
}

fn repository_rows(path: &Path, data: &RepositoryData) -> Vec<ManagedRow> {
    let name = path.file_name().and_then(OsStr::to_str).map(str::to_owned);
    let branch = data.current_branch();
    let branch_label = branch.map(str::to_owned);
    let mut rows = vec![
        row(
            REPOSITORY_ROW_ID,
            copy::ENGINE_REPOSITORY,
            &name,
            Vec::new(),
            &copy::ABOUT_REPOSITORY_REMOTES,
        ),
        row(
            PATH_ROW_ID,
            copy::ENGINE_PATH,
            copy::home_relative(path),
            Vec::new(),
            &copy::ABOUT_REPOSITORY_PATH,
        ),
        row(
            BRANCH_ROW_ID,
            copy::ENGINE_BRANCH,
            &branch_label,
            Vec::new(),
            &copy::ABOUT_REPOSITORY_BRANCH,
        ),
    ];
    if data.remotes.is_empty() {
        rows.push(row(
            format!("{REMOTE_ROW_PREFIX}empty"),
            copy::REPO_SETTINGS_NO_REMOTES,
            String::new(),
            Vec::new(),
            &copy::ABOUT_ROW_NO_REMOTES,
        ));
    }
    rows.extend(data.remotes.iter().map(|remote| {
        let fetch = action(copy::COMMAND_FETCH, ManagedCommand::Fetch(remote.name.clone()));
        let push = match branch {
            Some(_) => action(copy::COMMAND_PUSH, ManagedCommand::Push(remote.name.clone())),
            None => unavailable_action(
                copy::COMMAND_PUSH,
                ManagedCommand::Push(remote.name.clone()),
                copy::COMMAND_NO_BRANCH_PUSH.as_str(),
            ),
        };
        row(
            format!("{REMOTE_ROW_PREFIX}{}", remote.name),
            &remote.name,
            &remote.sanitized_url,
            vec![fetch, push],
            &copy::ABOUT_ROW_ENGINE_REMOTE,
        )
    }));
    rows
}

pub fn consent_rows(
    grants: Option<&RemoteDeploymentConsentList>,
    known_hosts_failure: Option<&str>,
) -> Vec<ManagedRow> {
    let refused = known_hosts_failure.map(|failure| {
        row(
            format!("{CONSENT_ROW_PREFIX}known-hosts"),
            copy::REMOTE_KNOWN_HOSTS_UNAVAILABLE,
            failure,
            Vec::new(),
            &copy::ABOUT_ROW_KNOWN_HOSTS,
        )
    });
    let listed = match grants {
        Some(grants) if grants.grants.is_empty() => vec![row(
            format!("{CONSENT_ROW_PREFIX}empty"),
            copy::ENGINE_CONSENT_EMPTY,
            String::new(),
            Vec::new(),
            &copy::ABOUT_ROW_NO_CONSENT,
        )],
        Some(grants) => grants.grants.iter().map(consent_row).collect(),
        None => vec![row(
            format!("{CONSENT_ROW_PREFIX}unavailable"),
            copy::ENGINE_REMOTE_UNAVAILABLE,
            copy::ENGINE_REMOTE_UNAVAILABLE_HINT.as_str(),
            Vec::new(),
            &copy::ABOUT_ROW_REMOTE_UNAVAILABLE,
        )],
    };
    refused.into_iter().chain(listed).collect()
}

pub fn repository_engine_rows(repository: Option<(&Path, &RepositoryData)>) -> Vec<ManagedRow> {
    match repository {
        Some((path, data)) => repository_rows(path, data),
        None => vec![row(
            format!("{REMOTE_ROW_PREFIX}none"),
            copy::ENGINE_NO_REPOSITORY,
            String::new(),
            Vec::new(),
            &copy::ABOUT_ROW_NO_REPOSITORY,
        )],
    }
}

pub fn fetch_outcome_rows(outcome: &FetchOutcome) -> Vec<ManagedRow> {
    let mut rows = vec![row(
        format!("{UPDATE_ROW_PREFIX}remote"),
        copy::ENGINE_FETCHED,
        &outcome.remote_name,
        Vec::new(),
        &copy::ABOUT_ROW_FETCHED,
    )];
    rows.extend(outcome.updates.iter().map(|update| {
        row(
            format!("{UPDATE_ROW_PREFIX}{}", update.ref_name),
            &update.ref_name,
            copy::arrow(&update.old_oid, &update.new_oid),
            Vec::new(),
            &copy::ABOUT_ROW_REF_UPDATE,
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
            &copy::ABOUT_ROW_PUSHED,
        ),
        row(
            format!("{UPDATE_ROW_PREFIX}local"),
            copy::ENGINE_LOCAL_OID,
            &outcome.local_oid,
            Vec::new(),
            &copy::ABOUT_ROW_LOCAL_COMMIT,
        ),
        row(
            format!("{UPDATE_ROW_PREFIX}advertised"),
            copy::ENGINE_ADVERTISED_OID,
            &outcome.advertised_remote_oid,
            Vec::new(),
            &copy::ABOUT_ROW_ADVERTISED_COMMIT,
        ),
        row(
            format!("{UPDATE_ROW_PREFIX}remote-oid"),
            copy::ENGINE_REMOTE_OID,
            &outcome.remote_oid,
            Vec::new(),
            &copy::ABOUT_ROW_REMOTE_COMMIT,
        ),
    ]
}
