use std::ffi::OsStr;
use std::path::Path;

use shared_types::remote_consent::RemoteDeploymentConsentList;
use shared_types::{FetchOutcome, PushOutcome};

use super::managed::{action, row};
use super::{ManagedCommand, ManagedRow, RepositoryData};
use crate::copy;

const CONSENT_ROW_PREFIX: &str = "engine-consent-";
const REMOTE_ROW_PREFIX: &str = "engine-remote-";
const UPDATE_ROW_PREFIX: &str = "engine-update-";
const REPOSITORY_ROW_ID: &str = "engine-repository";
const PATH_ROW_ID: &str = "engine-path";
const BRANCH_ROW_ID: &str = "engine-branch";

fn consent_rows(grants: &RemoteDeploymentConsentList) -> Vec<ManagedRow> {
    if grants.grants.is_empty() {
        return vec![row(
            format!("{CONSENT_ROW_PREFIX}empty"),
            copy::ENGINE_CONSENT_EMPTY,
            copy::ENGINE_CONSENT_EMPTY_HINT,
            Vec::new(),
        )];
    }
    grants
        .grants
        .iter()
        .map(|grant| {
            let key = grant.consent_key();
            let proxy = grant.proxy_jump.as_ref().or(grant.proxy_command.as_ref()).cloned();
            row(
                format!("{CONSENT_ROW_PREFIX}{key}"),
                copy::consent_destination(grant.user.as_deref(), &grant.host, grant.port),
                &proxy,
                vec![action(copy::ACTION_REVOKE, ManagedCommand::RevokeConsent(key))],
            )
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
        let actions = if branch.is_some() { vec![fetch, push] } else { vec![fetch] };
        row(
            format!("{REMOTE_ROW_PREFIX}{}", remote.name),
            &remote.name,
            &remote.sanitized_url,
            actions,
        )
    }));
    rows
}

pub fn engine_rows(
    grants: Option<&RemoteDeploymentConsentList>,
    repository: Option<(&Path, &RepositoryData)>,
) -> Vec<ManagedRow> {
    let mut rows = match grants {
        Some(grants) => consent_rows(grants),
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
    rows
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
