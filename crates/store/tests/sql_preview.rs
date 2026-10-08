use diesel::prelude::*;
use diesel::sql_types::{Nullable, Text};
use shared_types::preview::{
    PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand, PreviewIdentity,
    PreviewLocalAuthorization, PreviewPhase, PreviewProposal, PreviewReadiness, PreviewStopReason,
};
use store::open_app_sql_store;

use crate::sql_support::{
    PROVIDER_REPOSITORY_ID_SEED, PULL_REQUEST_ID_SEED, open_in, pull_request, scratch, seed_chain,
    seeded_oid,
};

const REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECRET_VALUE: &str = "not-a-persisted-secret";

#[derive(QueryableByName)]
struct StoredSettings {
    #[diesel(sql_type = Text)]
    proposal_json: String,
    #[diesel(sql_type = Nullable<Text>)]
    local_authorization_json: Option<String>,
}

fn identity(repository: &str, provider: &str, pull_request: &str) -> PreviewIdentity {
    PreviewIdentity {
        repository_identity: repository.to_owned(),
        provider_repository_id: provider.to_owned(),
        pull_request_id: pull_request.to_owned(),
        revision: REVISION.to_owned(),
    }
}

fn proposal() -> PreviewProposal {
    PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: "web".to_owned(),
        image: IMAGE.to_owned(),
        toolchain: "node20".to_owned(),
        install: PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] },
        start: PreviewCommand { executable: "npm".to_owned(), args: vec!["run".to_owned()] },
        readiness: PreviewReadiness { port: 3000, route: "/health".to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: true, interaction: false },
        requirements: Vec::new(),
    }
}

fn authorization(proposal: &PreviewProposal) -> PreviewLocalAuthorization {
    PreviewLocalAuthorization {
        proposal_sha256: proposal.digest().expect("digest"),
        secret_refs: vec!["keychain:test_preview".to_owned().try_into().expect("reference")],
        allowed_requirements: Vec::new(),
    }
}

#[test]
fn settings_for_two_repositories_and_pull_requests_never_cross() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let first = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let second = identity(
        "directory:3:4",
        "33333333333333333333333333333333",
        "44444444444444444444444444444444",
    );
    let identities = [first.clone(), second.clone()];
    assert_eq!(identities.len(), 2);
    for identity in identities {
        store.put_preview_proposal(identity.clone(), proposal()).expect("save proposal");
        store
            .set_preview_authorization(identity.clone(), authorization(&proposal()))
            .expect("authorize");
        assert_eq!(
            store.get_preview_settings(identity.clone()).expect("load").expect("present").identity,
            identity
        );
    }
    let mut missing = first;
    missing.pull_request_id = "55555555555555555555555555555555".to_owned();
    assert!(store.get_preview_settings(missing).expect("load missing").is_none());
}

#[test]
fn proposal_update_revokes_local_authorization_and_invalid_input_is_not_saved() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let proposal = proposal();
    store.put_preview_proposal(identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    store.put_preview_proposal(identity.clone(), proposal.clone()).expect("unchanged proposal");
    assert!(
        store
            .get_preview_settings(identity.clone())
            .expect("load")
            .expect("present")
            .local_authorization
            .is_some()
    );
    let mut changed = proposal;
    changed.start.args.push("serve".to_owned());
    store.put_preview_proposal(identity.clone(), changed).expect("new proposal");
    assert!(
        store
            .get_preview_settings(identity.clone())
            .expect("load")
            .expect("present")
            .local_authorization
            .is_none()
    );
    let mut invalid = proposal();
    invalid.project_root = "../private".to_owned();
    assert!(store.put_preview_proposal(identity.clone(), invalid).is_err());
    assert!(store.begin_preview_session(identity).is_err());
}

#[test]
fn persisted_preview_rows_contain_references_but_no_secret_or_guest_token() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let proposal = proposal();
    store.put_preview_proposal(identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    let mut rejected = proposal;
    rejected.start.args.push(format!("API_TOKEN={SECRET_VALUE}"));
    assert!(store.put_preview_proposal(identity, rejected).is_err());
    let mut connection = open_in(directory.path());
    let rows: Vec<StoredSettings> =
        diesel::sql_query("SELECT proposal_json, local_authorization_json FROM preview_settings")
            .load(&mut connection)
            .expect("stored rows");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert!(
        row.local_authorization_json
            .as_ref()
            .expect("authorization")
            .contains("keychain:test_preview")
    );
    assert!(!row.proposal_json.contains(SECRET_VALUE));
    assert!(!row.local_authorization_json.as_ref().expect("authorization").contains(SECRET_VALUE));
    assert!(!row.proposal_json.contains("guestToken"));
}

#[test]
fn restarted_session_is_stopped_and_stale_generation_cannot_advance() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let proposal = proposal();
    store.put_preview_proposal(identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    assert_eq!(session.phase, PreviewPhase::Preparing);
    assert!(
        store
            .advance_preview_session(
                identity.clone(),
                session.generation + 1,
                PreviewPhase::Installing,
                None,
                None,
                false
            )
            .is_err()
    );
    let transitioned = store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Installing,
            None,
            None,
            false,
        )
        .expect("installing");
    assert_eq!(transitioned.phase, PreviewPhase::Installing);
    assert_eq!(store.recover_preview_sessions().expect("recover"), 1);
    let stopped = store.get_preview_session(identity).expect("load").expect("session");
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
    assert_eq!(stopped.stop_reason, Some(PreviewStopReason::Restarted));
    assert!(stopped.cleanup_error);
}

#[test]
fn revised_pull_request_head_refuses_old_preview_revision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("aa"));
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        &PROVIDER_REPOSITORY_ID_SEED
            .repeat(store::RECORD_ID_LENGTH / PROVIDER_REPOSITORY_ID_SEED.len()),
        &PULL_REQUEST_ID_SEED.repeat(store::RECORD_ID_LENGTH / PULL_REQUEST_ID_SEED.len()),
    );
    let proposal = proposal();
    store.put_preview_proposal(identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    assert!(
        store
            .begin_preview_session_for_pull_request(identity.clone())
            .expect("head check")
            .is_some()
    );
    let mut connection = open_in(directory.path());
    let mut advanced = pull_request(&seeded_oid("bb"));
    advanced.fetched_at += 1;
    store::upsert_pull_request(&mut connection, &advanced).expect("new head");
    assert!(store.begin_preview_session_for_pull_request(identity).expect("stale check").is_none());
}
