#[path = "support/preview_workspace_seed.rs"]
mod preview_workspace_seed;

#[path = "support/preview_seed.rs"]
mod preview_seed;

use crate::sql_support::{
    PROVIDER_REPOSITORY_ID_SEED, PULL_REQUEST_ID_SEED, open_store, pull_request, scratch,
    seed_chain, seeded_id, seeded_oid,
};
use shared_types::preview::{
    PREVIEW_SCHEMA_VERSION, PreviewApproval, PreviewCapabilities, PreviewCommand, PreviewIdentity,
    PreviewLocalAuthorization, PreviewPhase, PreviewProposal, PreviewProposalLayer,
    PreviewReadiness, PreviewStartOutcome, PreviewStopReason, PreviewUnavailable,
};
use shared_types::preview_backend::PreviewBackend;
use shared_types::preview_recipe::{PreviewRecipe, PreviewRecipeFile, PreviewRecipeSource};
use shared_types::repository_configuration::ConfigurationScope;
use store::open_app_sql_store;

const REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECRET_VALUE: &str = "not-a-persisted-secret";
const PREVIEW_PROVIDER_REPOSITORY: &str = "preview-provider";
const PREVIEW_PULL_REQUEST: &str = "preview-pull-request";
const PREVIEW_ENDPOINT: &str = "http://127.0.0.1:32001";
const UNTRUSTED_ENDPOINT: &str = "http://example.invalid:32001";
const VM_SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const VM_PROVIDER_ID: &str = "11111111111111111111111111111111";
const VM_PULL_ID: &str = "22222222222222222222222222222222";
const CURRENT_PREVIEW_OWNER: &str = "current-preview-owner";
const SINGLE_VM_CAPACITY: usize = 1;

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
        egress_hosts: Vec::new(),
        backend: None,
        recipe: None,
    }
}

fn put_proposal(
    store: &store::SqlStore,
    identity: PreviewIdentity,
    proposal: PreviewProposal,
) -> shared_errors::Result<()> {
    let layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: proposal.clone(),
    }];
    let expected =
        store.get_preview_settings(identity.clone())?.map(|settings| settings.proposal_sha256);
    store.put_preview_layers(identity, layers, proposal, expected).map(drop)
}

fn authorization(proposal: &PreviewProposal) -> PreviewLocalAuthorization {
    PreviewLocalAuthorization {
        proposal_sha256: proposal.digest().expect("digest"),
        secret_refs: vec!["keychain:test_preview".to_owned().try_into().expect("reference")],
        allowed_requirements: Vec::new(),
        allowed_hosts: Vec::new(),
    }
}

#[test]
fn preview_stop_request_is_fenced_and_cleared_on_new_generation() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity("directory:1:2", VM_PROVIDER_ID, VM_PULL_ID);
    let configured = proposal();
    put_proposal(&store, identity.clone(), configured).expect("proposal");
    store
        .set_preview_authorization(identity.clone(), authorization(&proposal()))
        .expect("authorization");
    preview_seed::current_pull_request(&store, &identity);
    let session = store
        .begin_preview_session_for_pull_request_with_owner(identity.clone(), None)
        .expect("session")
        .expect("current pull request");
    let owner = "owner".to_owned();
    assert!(
        store
            .claim_preview_session_owner(identity.clone(), session.generation, None, owner.clone())
            .expect("claim")
    );
    assert!(
        !store
            .request_preview_stop(identity.clone(), session.generation + 1, owner.clone())
            .expect("old generation")
    );
    assert!(
        !store
            .request_preview_stop(identity.clone(), session.generation, "other".to_owned())
            .expect("other owner")
    );
    assert!(
        store
            .request_preview_stop(identity.clone(), session.generation, owner.clone())
            .expect("request")
    );
    assert!(
        store
            .get_durable_preview_session(identity.clone())
            .expect("read")
            .expect("record")
            .stop_requested
    );
    store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Stopping,
            None,
            Some(PreviewStopReason::Cancelled),
            false,
        )
        .expect("stopping");
    store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Stopped,
            None,
            Some(PreviewStopReason::Cancelled),
            false,
        )
        .expect("stopped");
    assert!(
        !store.request_preview_stop(identity.clone(), session.generation, owner).expect("terminal")
    );
    preview_seed::current_pull_request(&store, &identity);
    let next = store
        .begin_preview_session_for_pull_request_with_owner(identity.clone(), None)
        .expect("next session")
        .expect("current pull request");
    assert!(next.generation > session.generation);
    assert!(
        !store
            .get_durable_preview_session(identity)
            .expect("read next")
            .expect("next record")
            .stop_requested
    );
}

#[test]
fn preview_endpoint_is_local_fenced_and_cleared_when_stopping() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity("directory:1:2", VM_PROVIDER_ID, VM_PULL_ID);
    put_proposal(&store, identity.clone(), proposal()).expect("proposal");
    store
        .set_preview_authorization(identity.clone(), authorization(&proposal()))
        .expect("authorization");
    preview_seed::current_pull_request(&store, &identity);
    let session = store
        .begin_preview_session_for_pull_request_with_owner(identity.clone(), None)
        .expect("session")
        .expect("current pull request");
    store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Starting,
            None,
            None,
            false,
        )
        .expect("starting");
    store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Running,
            None,
            None,
            false,
        )
        .expect("running");
    assert!(
        store
            .set_preview_endpoint(
                identity.clone(),
                session.generation,
                UNTRUSTED_ENDPOINT.to_owned()
            )
            .is_err()
    );
    assert!(
        store
            .set_preview_endpoint(
                identity.clone(),
                session.generation + 1,
                PREVIEW_ENDPOINT.to_owned()
            )
            .is_err()
    );
    store
        .set_preview_endpoint(identity.clone(), session.generation, PREVIEW_ENDPOINT.to_owned())
        .expect("endpoint");
    assert_eq!(
        store.get_preview_session(identity.clone()).expect("read").expect("record").endpoint,
        Some(PREVIEW_ENDPOINT.to_owned())
    );
    store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Stopping,
            None,
            Some(PreviewStopReason::Cancelled),
            false,
        )
        .expect("stopping");
    assert_eq!(store.get_preview_session(identity).expect("read").expect("record").endpoint, None);
}

#[test]
fn late_preview_draft_write_cannot_replace_newer_proposal() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity("directory:1:2", PREVIEW_PROVIDER_REPOSITORY, PREVIEW_PULL_REQUEST);
    let first = proposal();
    put_proposal(&store, identity.clone(), first.clone()).expect("first proposal");
    let prior_digest = first.digest().expect("first digest");
    let mut newest = first.clone();
    newest.start.args.push("newest".to_owned());
    let mut older = first;
    older.start.args.push("older".to_owned());
    let invalid_layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: older.clone(),
    }];
    assert!(matches!(
        store.put_preview_layers(
            identity.clone(),
            invalid_layers,
            older.clone(),
            Some("bad".to_owned())
        ),
        Err(shared_errors::Error::Validation { .. })
    ));
    let newest_layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: newest.clone(),
    }];
    store
        .put_preview_layers(
            identity.clone(),
            newest_layers,
            newest.clone(),
            Some(prior_digest.clone()),
        )
        .expect("newer write");
    let older_layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: older.clone(),
    }];
    let stale = store.put_preview_layers(identity.clone(), older_layers, older, Some(prior_digest));
    assert!(matches!(stale, Err(shared_errors::Error::PreviewDraftStale)));
    let persisted = store.get_preview_settings(identity).expect("read settings").expect("settings");
    assert_eq!(persisted.proposal, newest);
}

#[test]
fn approval_compares_the_reviewed_digest_inside_the_settings_transaction() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity("directory:1:2", PREVIEW_PROVIDER_REPOSITORY, PREVIEW_PULL_REQUEST);
    let first = proposal();
    put_proposal(&store, identity.clone(), first).expect("first proposal");
    let reviewed_digest = store
        .get_preview_settings(identity.clone())
        .expect("read")
        .expect("settings")
        .proposal_sha256;
    let mut second = proposal();
    second.start.args.push("changed".to_owned());
    put_proposal(&store, identity.clone(), second.clone()).expect("second proposal");

    let rejected = store.approve_preview_proposal(
        identity.clone(),
        reviewed_digest,
        PreviewApproval::Configuration,
    );
    assert!(matches!(rejected, Err(shared_errors::Error::PreviewProposalStale)));
    let stored = store.get_preview_settings(identity.clone()).expect("read").expect("settings");
    assert_eq!(stored.proposal, second);
    assert!(stored.local_authorization.is_none());

    store
        .approve_preview_proposal(
            identity.clone(),
            stored.proposal_sha256.clone(),
            PreviewApproval::Configuration,
        )
        .expect("approve reviewed proposal");
    let approved = store.get_preview_settings(identity).expect("read").expect("settings");
    assert_eq!(
        approved.local_authorization.expect("authorization").proposal_sha256,
        stored.proposal_sha256
    );
}

#[test]
fn preview_recovery_does_not_stop_session_with_vm_residue() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity("directory:1:2", VM_PROVIDER_ID, VM_PULL_ID);
    let configured = proposal();
    put_proposal(&store, identity.clone(), configured.clone()).expect("proposal");
    store
        .set_preview_authorization(identity.clone(), authorization(&configured))
        .expect("authorization");
    preview_seed::current_pull_request(&store, &identity);
    let session = store
        .begin_preview_session_for_pull_request_with_owner(identity.clone(), None)
        .expect("session")
        .expect("current pull request");
    store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Starting,
            None,
            None,
            false,
        )
        .expect("starting");
    store
        .record_preview_vm(
            identity.clone(),
            session.generation,
            VM_SESSION_ID.to_owned(),
            directory.path().join("share").to_str().expect("share").to_owned(),
            directory.path().join("scratch").to_str().expect("scratch").to_owned(),
        )
        .expect("VM record");
    let pending = store.list_preview_recovery_vms().expect("pending VMs");
    assert_eq!(pending.len(), 1);
    assert_eq!(store.recover_preview_sessions().expect("recover with VM"), 0);
    assert_eq!(
        store.get_preview_session(identity.clone()).expect("session").expect("record").phase,
        PreviewPhase::Starting
    );
    store.clear_preview_vm(identity.clone(), session.generation).expect("clear VM");
    assert_eq!(store.recover_preview_sessions().expect("recover without VM"), 1);
    assert_eq!(
        store.get_preview_session(identity).expect("session").expect("record").phase,
        PreviewPhase::Stopped
    );
}

#[tokio::test]
async fn concurrent_preview_admissions_reserve_the_only_host_slot() {
    use std::sync::{Arc, Barrier};

    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("aa")).await;
    let provider = PROVIDER_REPOSITORY_ID_SEED
        .repeat(store::RECORD_ID_LENGTH / PROVIDER_REPOSITORY_ID_SEED.len());
    let pull_request =
        PULL_REQUEST_ID_SEED.repeat(store::RECORD_ID_LENGTH / PULL_REQUEST_ID_SEED.len());
    let identities = [
        identity("directory:1:2", &provider, &pull_request),
        identity("directory:3:4", &provider, &pull_request),
    ];
    let configured = proposal();
    for identity in &identities {
        put_proposal(&store, identity.clone(), configured.clone()).expect("proposal");
        store
            .set_preview_authorization(identity.clone(), authorization(&configured))
            .expect("authorization");
    }
    let worker_count = identities.len();
    let barrier = Arc::new(Barrier::new(worker_count));
    let peers = (0..worker_count)
        .map(|_| store::open_peer_sql_store(directory.path()).expect("peer"))
        .collect::<Vec<_>>();
    let workers = identities
        .into_iter()
        .zip(peers)
        .map(|(identity, peer)| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                peer.begin_preview_session_with_capacity(
                    identity,
                    CURRENT_PREVIEW_OWNER.to_owned(),
                    SINGLE_VM_CAPACITY,
                )
                .expect("admission")
            })
        })
        .collect::<Vec<_>>();
    let outcomes =
        workers.into_iter().map(|worker| worker.join().expect("worker")).collect::<Vec<_>>();
    assert_eq!(outcomes.len(), worker_count);
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| matches!(outcome, PreviewStartOutcome::Session(_)))
            .count(),
        SINGLE_VM_CAPACITY
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| matches!(
                outcome,
                PreviewStartOutcome::Unavailable(PreviewUnavailable::Capacity)
            ))
            .count(),
        SINGLE_VM_CAPACITY
    );
    let sessions = store.list_preview_sessions_for_recovery().expect("sessions");
    assert_eq!(sessions.len(), SINGLE_VM_CAPACITY);
    assert_eq!(sessions[0].session.phase, PreviewPhase::Preparing);
}

#[test]
fn interrupted_session_keeps_worktree_identity_until_cleanup_is_recorded() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    preview_seed::current_pull_request(&store, &identity);
    let session = store
        .begin_preview_session_for_pull_request_with_owner(identity.clone(), None)
        .expect("begin")
        .expect("current pull request");
    preview_workspace_seed::workspace(
        &store,
        &identity,
        "/tmp/source/.git",
        "check-0123456789abcdef0123456789abcdef",
        "/tmp/gitvane-local-checks-v1/check-0123456789abcdef0123456789abcdef",
    );
    let pending = store.list_preview_recovery_workspaces().expect("pending recovery");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].identity, identity);
    assert_eq!(store.recover_preview_sessions().expect("recover unowned"), 0);
    assert_eq!(
        store.get_preview_session(identity.clone()).expect("load").expect("session").phase,
        PreviewPhase::Preparing
    );
    store.clear_preview_workspace(identity.clone(), session.generation).expect("cleanup recorded");
    assert_eq!(store.recover_preview_sessions().expect("recover"), 1);
    assert_eq!(
        store.get_preview_session(identity).expect("load").expect("session").phase,
        PreviewPhase::Stopped
    );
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
        put_proposal(&store, identity.clone(), proposal()).expect("save proposal");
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
    let original = proposal();
    put_proposal(&store, identity.clone(), original.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&original)).expect("authorize");
    put_proposal(&store, identity.clone(), original.clone()).expect("unchanged proposal");
    assert!(
        store
            .get_preview_settings(identity.clone())
            .expect("load")
            .expect("present")
            .local_authorization
            .is_some()
    );
    let mut changed = original;
    changed.start.args.push("serve".to_owned());
    put_proposal(&store, identity.clone(), changed).expect("new proposal");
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
    assert!(put_proposal(&store, identity.clone(), invalid).is_err());
    preview_seed::current_pull_request(&store, &identity);
    assert!(store.begin_preview_session_for_pull_request_with_owner(identity, None).is_err());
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
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    let mut rejected = proposal;
    rejected.start.args.push(format!("API_TOKEN={SECRET_VALUE}"));
    assert!(put_proposal(&store, identity.clone(), rejected).is_err());
    let stored = store.get_preview_settings(identity).expect("stored settings").expect("present");
    let proposal_json = serde_json::to_string(&stored.proposal).expect("proposal json");
    let authorization_json =
        serde_json::to_string(&stored.local_authorization.expect("authorization"))
            .expect("authorization json");
    assert!(authorization_json.contains("keychain:test_preview"));
    assert!(!proposal_json.contains(SECRET_VALUE));
    assert!(!authorization_json.contains(SECRET_VALUE));
    assert!(!proposal_json.contains("guestToken"));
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
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    preview_seed::current_pull_request(&store, &identity);
    let session = store
        .begin_preview_session_for_pull_request_with_owner(identity.clone(), None)
        .expect("begin")
        .expect("current pull request");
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

#[tokio::test]
async fn revised_pull_request_head_refuses_old_preview_revision() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("aa")).await;
    let identity = identity(
        "directory:1:2",
        &PROVIDER_REPOSITORY_ID_SEED
            .repeat(store::RECORD_ID_LENGTH / PROVIDER_REPOSITORY_ID_SEED.len()),
        &PULL_REQUEST_ID_SEED.repeat(store::RECORD_ID_LENGTH / PULL_REQUEST_ID_SEED.len()),
    );
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    assert!(
        store
            .begin_preview_session_for_pull_request_with_owner(identity.clone(), None)
            .expect("head check")
            .is_some()
    );
    let mut advanced = pull_request(&seeded_oid("bb"));
    advanced.fetched_at += 1;
    store.upsert_pull_request(advanced).await.expect("new head");
    assert!(
        store
            .begin_preview_session_for_pull_request_with_owner(identity, None)
            .expect("stale check")
            .is_none()
    );
}

#[test]
fn the_backend_holds_for_the_repository_and_needs_a_new_approval() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let first = identity("directory:1:2", PREVIEW_PROVIDER_REPOSITORY, PREVIEW_PULL_REQUEST);
    let later = identity("directory:1:2", PREVIEW_PROVIDER_REPOSITORY, "another-pull-request");
    put_proposal(&store, first.clone(), proposal()).expect("settings");
    store.set_preview_authorization(first.clone(), authorization(&proposal())).expect("approve");
    let backend = PreviewBackend::parse("https://api.example.test", "API_URL").expect("backend");
    store.set_preview_backend(first.clone(), Some(backend.clone())).expect("set");
    put_proposal(&store, later.clone(), proposal()).expect("later settings");
    for identity in [first, later] {
        let held = store.get_preview_settings(identity).expect("read").expect("settings");
        assert_eq!(held.proposal.backend.as_ref(), Some(&backend));
        assert_eq!(held.local_authorization, None);
    }
}

#[tokio::test]
async fn an_approved_recipe_holds_for_own_pull_requests_and_never_for_a_fork() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("aa")).await;
    let provider = seeded_id(PROVIDER_REPOSITORY_ID_SEED);
    let mut identities = Vec::new();
    for (number, seed, branch) in
        [(31, "a1", Some("own")), (32, "a2", Some("next")), (33, "a3", None)]
    {
        let mut record = pull_request(&seeded_oid("aa"));
        record.id = seeded_id(seed);
        record.number = number;
        record.remote_pull_request_id = format!("pr-{number}");
        record.facts.presence.head_ref_name = true;
        record.facts.head_ref_name = branch.map(str::to_owned);
        store.upsert_pull_request(record.clone()).await.expect("pull request");
        identities.push(identity("directory:1:2", provider.as_str(), record.id.as_str()));
    }
    identities.push(identity("directory:1:2", provider.as_str(), seeded_id("a4").as_str()));
    let recipe = PreviewRecipe {
        source: PreviewRecipeSource::Compose,
        files: vec![PreviewRecipeFile { path: "compose.yaml".to_owned(), sha256: "a".repeat(64) }],
        services: Vec::new(),
        entries: Vec::new(),
        unreadable: Vec::new(),
        start_script: None,
    };
    let approved = PreviewProposal { recipe: Some(recipe), ..proposal() };
    let digest = approved.digest().expect("digest");
    put_proposal(&store, identities[0].clone(), approved.clone()).expect("first");
    store
        .approve_preview_proposal(identities[0].clone(), digest, PreviewApproval::Configuration)
        .expect("approve");
    let held = |identity: &PreviewIdentity, proposal: &PreviewProposal| {
        put_proposal(&store, identity.clone(), proposal.clone()).expect("settings");
        let settings = store.get_preview_settings(identity.clone()).expect("read");
        settings.expect("settings").local_authorization.is_some()
    };
    let mut changed = approved.clone();
    changed.start.args.push("changed".to_owned());
    let mut unreadable = approved.clone();
    unreadable.recipe.as_mut().expect("recipe").unreadable.push("web/manage.py".to_owned());
    assert!(!held(&identities[1], &changed));
    assert!(!held(&identities[1], &unreadable));
    assert!(held(&identities[1], &approved));
    assert!(!held(&identities[2], &approved), "a fork asks again");
    assert!(!held(&identities[3], &approved), "an unknown origin asks again");
}
