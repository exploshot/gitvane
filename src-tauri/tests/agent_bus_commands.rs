use agents::{LeaseService, SystemLeaseClock};
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use ngg::agent_bus_commands;
use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::{AgentBusRejection, Error};
use shared_types::AgentRunId;
use shared_types::agent_bus::{
    BusDeliveryId, BusMessageKind, BusPageRequest, BusPrincipalId, MailboxMode,
    SendBusMessageRequest,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::Manager;
use tauri::ipc::Channel;
use workspace_runtime::agent_bus::{BUS_DEFAULT_PENDING_CAP, BusService};
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const CONVERSATION_PAGE_LIMIT: u32 = 10;
const EXPECTED_CONVERSATION_ROWS: usize = 2;
const AGENT_WORKERS: usize = 4;
const UNADMITTED_RUN_SEED: u8 = 7;
const UNADMITTED_HELD_DELIVERY_ID: &str = "unadmitted-held-delivery";
const HELD_RUN_SEED: u8 = 8;
const EXPECTED_RUN_MAILBOXES: usize = 1;

#[derive(QueryableByName)]
struct StoredMode {
    #[diesel(sql_type = Text)]
    mode: String,
}

#[tokio::test]
async fn held_run_delivery_can_be_listed_and_released_after_accept() {
    let app = tauri::test::mock_app();
    let directory = tempfile::TempDir::new().expect("bus test directory");
    let repository = directory.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let repository = repository.canonicalize().expect("canonical repository");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository).expect("repository identity"),
            &repository,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let repository_id = scope
        .admit(&repository)
        .expect("admission")
        .common()
        .to_str()
        .expect("UTF-8 repository")
        .to_owned();
    let run_id = AgentRunId::from_bytes([HELD_RUN_SEED; 16]);
    let principal = BusPrincipalId(run_id.to_hex());
    let mut connection = store::open_migrated(&store::sql_database_path(directory.path()))
        .expect("bus SQL database");
    diesel::sql_query("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms) VALUES (?, 'group', ?, 'localTask', 'task', 'running', 'microVm', 0, 0, 'active', 1, 1)")
        .bind::<Text, _>(run_id.to_hex())
        .bind::<Text, _>(&repository_id)
        .execute(&mut connection)
        .expect("run population");
    diesel::sql_query("INSERT INTO bus_principals (id, kind, run_id, created_at_ms) VALUES (?, 'agent_run', ?, 1)")
        .bind::<Text, _>(&principal.0)
        .bind::<Text, _>(run_id.to_hex())
        .execute(&mut connection)
        .expect("principal population");
    diesel::sql_query("INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) VALUES (?, 'accept', ?, 1)")
        .bind::<Text, _>(&principal.0)
        .bind::<BigInt, _>(i64::from(BUS_DEFAULT_PENDING_CAP))
        .execute(&mut connection)
        .expect("mailbox population");
    let sql_store = Arc::new(store::open_app_sql_store(directory.path()).expect("bus SQL store"));
    let service = BusService::new(sql_store.bus().expect("bus"));
    let human = service.register_gui_human().await.expect("GUI human");
    assert!(app.manage(service));
    assert!(app.manage(run_services(scope, sql_store)));
    let state = app.state::<BusService>();
    let runs = app.state::<Arc<RunServices>>();
    agent_bus_commands::set_agent_bus_mailbox_mode(
        run_id,
        principal.clone(),
        MailboxMode::Hold,
        state.clone(),
        runs.clone(),
    )
    .await
    .expect("hold mailbox");
    connection
        .batch_execute(
            "INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('held-thread', 'note', 1)",
        )
        .expect("thread population");
    diesel::sql_query("INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, hop_count, sent_at_ms) VALUES ('held-message', 'held-thread', ?, 'human', 'note', 'body', 'digest', 'held-key', 0, 1)")
        .bind::<Text, _>(&human.0)
        .execute(&mut connection)
        .expect("message population");
    diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state) SELECT 'held-delivery', id, seq, ?, 'held' FROM bus_messages WHERE id = 'held-message'")
        .bind::<Text, _>(&principal.0)
        .execute(&mut connection)
        .expect("held delivery population");
    diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state) SELECT 'foreign-held-delivery', id, seq, ?, 'held' FROM bus_messages WHERE id = 'held-message'")
        .bind::<Text, _>(&human.0)
        .execute(&mut connection)
        .expect("foreign held delivery population");
    agent_bus_commands::set_agent_bus_mailbox_mode(
        run_id,
        principal.clone(),
        MailboxMode::Accept,
        state.clone(),
        runs.clone(),
    )
    .await
    .expect("accept mailbox");
    let page = agent_bus_commands::list_agent_bus_held_deliveries(
        run_id,
        BusPageRequest { recipient: principal.clone(), after_seq: 0, limit: 1 },
        state.clone(),
        runs.clone(),
    )
    .await
    .expect("held page");
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].state, shared_types::agent_bus::DeliveryState::Held);
    let wrong_principal = agent_bus_commands::release_agent_bus_held_delivery(
        run_id,
        human,
        page.rows[0].id.clone(),
        state.clone(),
        runs.clone(),
    )
    .await;
    assert!(matches!(
        wrong_principal,
        Err(IpcError { code: IpcErrorCode::AgentBusGrantDenied, .. })
    ));
    let wrong_delivery = agent_bus_commands::release_agent_bus_held_delivery(
        run_id,
        principal.clone(),
        shared_types::agent_bus::BusDeliveryId("foreign-held-delivery".to_owned()),
        state.clone(),
        runs.clone(),
    )
    .await;
    assert!(matches!(
        wrong_delivery,
        Err(IpcError { code: IpcErrorCode::AgentBusInvalidReference, .. })
    ));
    agent_bus_commands::release_agent_bus_held_delivery(
        run_id,
        principal,
        page.rows[0].id.clone(),
        state.clone(),
        runs.clone(),
    )
    .await
    .expect("release held delivery");
    let released = agent_bus_commands::list_agent_bus_held_deliveries(
        run_id,
        BusPageRequest { recipient: BusPrincipalId(run_id.to_hex()), after_seq: 0, limit: 1 },
        state,
        runs,
    )
    .await
    .expect("held page after release");
    assert!(released.rows.is_empty());
    let stored =
        diesel::sql_query("SELECT state AS mode FROM bus_deliveries WHERE id = 'held-delivery'")
            .get_result::<StoredMode>(&mut connection)
            .expect("delivery state");
    assert_eq!(stored.mode, "pending");
    let foreign = diesel::sql_query(
        "SELECT state AS mode FROM bus_deliveries WHERE id = 'foreign-held-delivery'",
    )
    .get_result::<StoredMode>(&mut connection)
    .expect("foreign delivery state");
    assert_eq!(foreign.mode, "held");
}

fn run_services(scope: Arc<RepositoryScope>, store: Arc<store::SqlStore>) -> Arc<RunServices> {
    let leases = Arc::new(
        LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock::default()))
            .expect("lease service"),
    );
    Arc::new(
        RunServices::new(
            scope,
            store,
            GitScheduler::new(Default::default()).unwrap(),
            leases,
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::default(),
        )
        .expect("run services"),
    )
}

#[tokio::test]
async fn gui_cannot_change_unowned_or_retired_mailbox() {
    let app = tauri::test::mock_app();
    let directory = tempfile::TempDir::new().expect("bus test directory");
    let repository = directory.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let repository = repository.canonicalize().expect("canonical repository");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository).expect("repository identity"),
            &repository,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let repository_id = scope
        .admit(&repository)
        .expect("admitted repository")
        .common()
        .to_str()
        .expect("UTF-8 repository ID")
        .to_owned();
    let run_id = AgentRunId::from_bytes([5; 16]);
    let other_run = AgentRunId::from_bytes([6; 16]);
    let mut connection = store::open_migrated(&store::sql_database_path(directory.path()))
        .expect("bus SQL database");
    diesel::sql_query("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms, resume_session_id) VALUES (?, 'group', ?, 'localTask', 'task', 'running', 'microVm', 0, 0, 'active', 1, 1, 'session'), (?, 'group', ?, 'localTask', 'task', 'running', 'microVm', 0, 0, 'active', 1, 1, NULL)")
        .bind::<Text, _>(run_id.to_hex())
        .bind::<Text, _>(&repository_id)
        .bind::<Text, _>(other_run.to_hex())
        .bind::<Text, _>(&repository_id)
        .execute(&mut connection)
        .expect("run population");
    diesel::sql_query("INSERT INTO bus_principals (id, kind, run_id, session_id, created_at_ms, retired_at_ms) VALUES (?, 'agent_run', ?, NULL, 1, NULL), (?, 'agent_run', ?, NULL, 1, NULL), ('retired-session', 'agent_session', ?, 'session', 1, 2)")
        .bind::<Text, _>(run_id.to_hex())
        .bind::<Text, _>(run_id.to_hex())
        .bind::<Text, _>(other_run.to_hex())
        .bind::<Text, _>(other_run.to_hex())
        .bind::<Text, _>(run_id.to_hex())
        .execute(&mut connection)
        .expect("principal population");
    connection.batch_execute("INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) SELECT id, 'accept', 50, 1 FROM bus_principals")
        .expect("mailbox population");
    let sql_store = Arc::new(store::open_app_sql_store(directory.path()).expect("bus SQL store"));
    let service = BusService::new(sql_store.bus().expect("bus"));
    service.register_gui_human().await.expect("GUI human");
    assert!(app.manage(service));
    assert!(app.manage(run_services(scope, sql_store)));
    let state = app.state::<BusService>();
    let runs = app.state::<Arc<RunServices>>();
    let mailboxes =
        agent_bus_commands::get_agent_bus_mailboxes(run_id, state.clone(), runs.clone())
            .await
            .expect("admitted run mailboxes");
    assert_eq!(mailboxes.len(), EXPECTED_RUN_MAILBOXES);
    for principal_id in
        [BusPrincipalId(other_run.to_hex()), BusPrincipalId("retired-session".to_owned())]
    {
        let result = agent_bus_commands::set_agent_bus_mailbox_mode(
            run_id,
            principal_id.clone(),
            MailboxMode::Refuse,
            state.clone(),
            runs.clone(),
        )
        .await;
        assert!(matches!(result, Err(IpcError { code: IpcErrorCode::AgentBusGrantDenied, .. })));
        let stored = diesel::sql_query("SELECT mode FROM bus_mailboxes WHERE principal_id = ?")
            .bind::<Text, _>(&principal_id.0)
            .get_result::<StoredMode>(&mut connection)
            .expect("unchanged mode");
        assert_eq!(stored.mode, "accept");
    }
}

#[tokio::test]
async fn gui_cannot_read_change_or_release_from_unadmitted_repository() {
    let app = tauri::test::mock_app();
    let directory = tempfile::TempDir::new().expect("bus test directory");
    let admitted = directory.path().join("admitted");
    let foreign = directory.path().join("foreign");
    git2::Repository::init(&admitted).expect("admitted repository");
    git2::Repository::init(&foreign).expect("foreign repository");
    let admitted = admitted.canonicalize().expect("canonical admitted repository");
    let foreign = foreign.canonicalize().expect("canonical foreign repository");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&admitted).expect("admitted identity"),
            &admitted,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    assert!(scope.admit(&admitted).is_ok());
    assert!(matches!(scope.admit(&foreign), Err(Error::RepositoryNotInSession { .. })));
    let foreign_repository_id =
        git_engine::repository_identity(foreign.to_str().expect("UTF-8 foreign repository"))
            .expect("foreign common directory");
    let run_id = AgentRunId::from_bytes([UNADMITTED_RUN_SEED; 16]);
    let principal_id = BusPrincipalId(run_id.to_hex());
    let mut connection = store::open_migrated(&store::sql_database_path(directory.path()))
        .expect("bus SQL database");
    diesel::sql_query("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms) VALUES (?, 'group', ?, 'localTask', 'task', 'running', 'microVm', 0, 0, 'active', 1, 1)")
        .bind::<Text, _>(run_id.to_hex())
        .bind::<Text, _>(foreign_repository_id.to_str().expect("UTF-8 common directory"))
        .execute(&mut connection)
        .expect("foreign run population");
    diesel::sql_query("INSERT INTO bus_principals (id, kind, run_id, created_at_ms) VALUES (?, 'agent_run', ?, 1)")
        .bind::<Text, _>(&principal_id.0)
        .bind::<Text, _>(run_id.to_hex())
        .execute(&mut connection)
        .expect("foreign principal population");
    diesel::sql_query("INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms) VALUES (?, 'accept', ?, 1)")
        .bind::<Text, _>(&principal_id.0)
        .bind::<BigInt, _>(i64::from(BUS_DEFAULT_PENDING_CAP))
        .execute(&mut connection)
        .expect("foreign mailbox population");
    let sql_store = Arc::new(store::open_app_sql_store(directory.path()).expect("bus SQL store"));
    let service = BusService::new(sql_store.bus().expect("bus"));
    let human = service.register_gui_human().await.expect("GUI human");
    connection.batch_execute("INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('foreign-held-thread', 'note', 1)")
        .expect("foreign held thread population");
    diesel::sql_query("INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, hop_count, sent_at_ms) VALUES ('foreign-held-message', 'foreign-held-thread', ?, 'human', 'note', 'body', 'digest', 'foreign-held-key', 0, 1)")
        .bind::<Text, _>(&human.0)
        .execute(&mut connection)
        .expect("foreign held message population");
    diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state) SELECT ?, id, seq, ?, 'held' FROM bus_messages WHERE id = 'foreign-held-message'")
        .bind::<Text, _>(UNADMITTED_HELD_DELIVERY_ID)
        .bind::<Text, _>(&principal_id.0)
        .execute(&mut connection)
        .expect("foreign held delivery population");
    assert!(app.manage(service));
    assert!(app.manage(run_services(scope, sql_store)));
    let state = app.state::<BusService>();
    let runs = app.state::<Arc<RunServices>>();
    let unguarded = state.run_mailboxes(run_id).await.expect("valid foreign run mailbox");
    assert_eq!(unguarded.len(), EXPECTED_RUN_MAILBOXES);
    assert_eq!(unguarded[0].principal_id, principal_id);
    let read =
        agent_bus_commands::get_agent_bus_mailboxes(run_id, state.clone(), runs.clone()).await;
    assert!(matches!(read, Err(IpcError { code: IpcErrorCode::RepositoryNotInSession, .. })));
    let change = agent_bus_commands::set_agent_bus_mailbox_mode(
        run_id,
        principal_id.clone(),
        MailboxMode::Refuse,
        state.clone(),
        runs,
    )
    .await;
    assert!(matches!(change, Err(IpcError { code: IpcErrorCode::RepositoryNotInSession, .. })));
    let held = diesel::sql_query("SELECT state AS mode FROM bus_deliveries WHERE id = ?")
        .bind::<Text, _>(UNADMITTED_HELD_DELIVERY_ID)
        .get_result::<StoredMode>(&mut connection)
        .expect("foreign held delivery exists");
    assert_eq!(held.mode, "held");
    let release = agent_bus_commands::release_held_bus_delivery(
        BusDeliveryId(UNADMITTED_HELD_DELIVERY_ID.to_owned()),
        state,
    )
    .await;
    assert!(matches!(release, Err(IpcError { code: IpcErrorCode::AgentBusInvalidReference, .. })));
    let held = diesel::sql_query("SELECT state AS mode FROM bus_deliveries WHERE id = ?")
        .bind::<Text, _>(UNADMITTED_HELD_DELIVERY_ID)
        .get_result::<StoredMode>(&mut connection)
        .expect("foreign delivery after denied GUI release");
    assert_eq!(held.mode, "held");
    let stored = diesel::sql_query("SELECT mode FROM bus_mailboxes WHERE principal_id = ?")
        .bind::<Text, _>(&principal_id.0)
        .get_result::<StoredMode>(&mut connection)
        .expect("unchanged mode");
    assert_eq!(stored.mode, "accept");
}

#[test]
fn bus_rejection_maps_to_ipc() {
    use AgentBusRejection as Reason;
    let cases = [
        (Reason::UnknownPrincipal, IpcErrorCode::AgentBusUnknownPrincipal),
        (Reason::UnknownThread, IpcErrorCode::AgentBusUnknownThread),
        (Reason::GrantDenied, IpcErrorCode::AgentBusGrantDenied),
        (Reason::MailboxRefused, IpcErrorCode::AgentBusMailboxRefused),
        (Reason::MailboxHeld, IpcErrorCode::AgentBusMailboxHeld),
        (Reason::QueueFull, IpcErrorCode::AgentBusQueueFull),
        (Reason::SubscriptionCapacity, IpcErrorCode::AgentBusSubscriptionCapacity),
        (Reason::DuplicateKeyConflict, IpcErrorCode::AgentBusDuplicateKeyConflict),
        (Reason::BodyTooLarge, IpcErrorCode::AgentBusBodyTooLarge),
        (Reason::InvalidBody, IpcErrorCode::AgentBusInvalidBody),
        (Reason::InvalidReference, IpcErrorCode::AgentBusInvalidReference),
        (Reason::RateLimited, IpcErrorCode::AgentBusRateLimited),
        (Reason::HopLimit, IpcErrorCode::AgentBusHopLimit),
        (Reason::LeaseLost, IpcErrorCode::AgentBusLeaseLost),
        (Reason::ClaimExpired, IpcErrorCode::AgentBusClaimExpired),
        (Reason::ClockRegression, IpcErrorCode::AgentBusClockRegression),
        (Reason::CursorExpired, IpcErrorCode::AgentBusCursorExpired),
        (Reason::StorageUnavailable, IpcErrorCode::AgentBusStorageUnavailable),
        (Reason::NetworkMountRefused, IpcErrorCode::AgentBusNetworkMountRefused),
        (Reason::GuiOwnerBusy, IpcErrorCode::AgentBusGuiOwnerBusy),
    ];
    let mapped =
        shared_errors::ERROR_CODES.iter().filter(|code| code.starts_with("agent_bus_")).count();
    assert!(!cases.is_empty());
    assert!(mapped > 0);
    assert_eq!(cases.len(), mapped);
    for (reason, expected) in cases {
        let source = Error::AgentBus { reason };
        let code = source.code();
        let ipc = IpcError::from(source);
        assert_eq!(ipc.code, expected);
        assert_eq!(serde_json::to_value(ipc.code).expect("serialize code").as_str(), Some(code));
        assert!(ipc.refusal.expect("typed bus refusal").matches_code(code));
    }
}

#[tokio::test]
async fn gui_bus_commands_send_read_page_and_persist_mode() {
    let app = tauri::test::mock_app();
    let directory = tempfile::TempDir::new().expect("bus test directory");
    let sql_store = Arc::new(store::open_app_sql_store(directory.path()).expect("bus SQL store"));
    let service = BusService::new(sql_store.bus().expect("bus store"));
    let human = service.register_gui_human().await.expect("gui principal");
    assert!(app.manage(service));
    let state = app.state::<BusService>();
    assert_eq!(
        agent_bus_commands::get_gui_bus_principal(state.clone()).await.expect("principal"),
        human
    );
    assert_eq!(
        agent_bus_commands::get_bus_mailbox_mode(state.clone()).await.expect("mode"),
        MailboxMode::Accept
    );
    let bridge = agent_bus_commands::bridge_review_bus_comment(
        "provider/thread-1".to_owned(),
        "comment-1".to_owned(),
        "review text".to_owned(),
        state.clone(),
    )
    .await
    .expect("bridge comment");
    let page = agent_bus_commands::list_bus_inbox(
        BusPageRequest { recipient: human.clone(), after_seq: 0, limit: 1 },
        state.clone(),
    )
    .await
    .expect("inbox");
    assert_eq!(page.rows.len(), 1);
    let delivery = agent_bus_commands::read_bus_message(
        page.rows[0].delivery.as_ref().expect("inbound delivery").id.clone(),
        state.clone(),
    )
    .await
    .expect("delivery");
    assert_eq!(delivery.message.body, "review text");
    assert_eq!(delivery.message.sender, bridge.principal_id);
    let receipt = agent_bus_commands::acknowledge_bus_delivery(
        delivery.id.clone(),
        delivery.claim_generation,
        state.clone(),
    )
    .await
    .expect("acknowledge");
    assert_eq!(receipt.state, shared_types::agent_bus::DeliveryState::Acked);
    let reply = agent_bus_commands::send_bus_message(
        SendBusMessageRequest {
            thread_id: bridge.thread_id.clone(),
            recipients: vec![bridge.principal_id.clone()],
            kind: BusMessageKind::ReviewReply,
            body: "reply text".to_owned(),
            idempotency_key: "reply-1".to_owned(),
            parent_message_id: Some(delivery.message.id),
        },
        state.clone(),
    )
    .await
    .expect("reply");
    assert_eq!(reply.body, "reply text");
    agent_bus_commands::set_bus_mailbox_mode(human.clone(), MailboxMode::Hold, state.clone())
        .await
        .expect("set mode");
    assert_eq!(
        agent_bus_commands::get_bus_mailbox_mode(state.clone()).await.expect("persisted mode"),
        MailboxMode::Hold
    );
    agent_bus_commands::bridge_review_bus_comment(
        "provider/thread-1".to_owned(),
        "comment-2".to_owned(),
        "held review".to_owned(),
        state.clone(),
    )
    .await
    .expect("held bridge comment");
    let held_page = agent_bus_commands::list_bus_inbox(
        BusPageRequest { recipient: human.clone(), after_seq: reply.seq, limit: 1 },
        state.clone(),
    )
    .await
    .expect("held inbox");
    assert_eq!(held_page.rows.len(), 1);
    assert_eq!(
        held_page.rows[0].delivery.as_ref().expect("held delivery").state,
        shared_types::agent_bus::DeliveryState::Held
    );
    agent_bus_commands::release_held_bus_delivery(
        held_page.rows[0].delivery.as_ref().expect("held delivery").id.clone(),
        state.clone(),
    )
    .await
    .expect("release held");
    let released = agent_bus_commands::read_bus_message(
        held_page.rows[0].delivery.as_ref().expect("held delivery").id.clone(),
        state.clone(),
    )
    .await
    .expect("released delivery");
    assert_eq!(released.state, shared_types::agent_bus::DeliveryState::Pending);
    let denied = agent_bus_commands::list_bus_inbox(
        BusPageRequest { recipient: bridge.principal_id.clone(), after_seq: 0, limit: 1 },
        state.clone(),
    )
    .await;
    assert!(matches!(denied, Err(IpcError { code: IpcErrorCode::AgentBusGrantDenied, .. })));
    let invalid = agent_bus_commands::list_bus_inbox(
        BusPageRequest { recipient: human.clone(), after_seq: 0, limit: 0 },
        state.clone(),
    )
    .await;
    assert!(matches!(invalid, Err(IpcError { code: IpcErrorCode::AgentBusInvalidReference, .. })));
    let forbidden_subscription = agent_bus_commands::subscribe_bus_changes(
        bridge.principal_id.clone(),
        0,
        Channel::new(|_| Ok(())),
        state.clone(),
    )
    .await;
    assert!(matches!(
        forbidden_subscription,
        Err(IpcError { code: IpcErrorCode::AgentBusGrantDenied, .. })
    ));
    let channel = Channel::new(|_| Ok(()));
    let subscription = agent_bus_commands::subscribe_bus_changes(human, 0, channel, state.clone())
        .await
        .expect("subscription");
    assert_eq!(subscription.initial_seq, 0);
    agent_bus_commands::unsubscribe_bus_changes(subscription.subscription_id, state.clone())
        .await
        .expect("unsubscribe");
    let rejected =
        agent_bus_commands::unsubscribe_bus_changes(subscription.subscription_id, state).await;
    assert!(matches!(rejected, Err(IpcError { code: IpcErrorCode::AgentBusInvalidReference, .. })));
}

#[tokio::test]
async fn agents_view_rehydrates_conversation_and_receipts_after_restart() {
    let directory = tempfile::TempDir::new().expect("bus test directory");
    let (human, bridge, incoming_id, outgoing_id) = {
        let app = tauri::test::mock_app();
        let sql_store =
            Arc::new(store::open_app_sql_store(directory.path()).expect("bus SQL store"));
        let service = BusService::new(sql_store.bus().expect("bus store"));
        let human = service.register_gui_human().await.expect("gui principal");
        assert!(app.manage(service));
        let state = app.state::<BusService>();
        let bridge = agent_bus_commands::bridge_review_bus_comment(
            "provider/restart-thread".to_owned(),
            "restart-comment".to_owned(),
            "incoming after restart".to_owned(),
            state.clone(),
        )
        .await
        .expect("incoming message");
        let inbox = agent_bus_commands::list_bus_inbox(
            BusPageRequest {
                recipient: human.clone(),
                after_seq: 0,
                limit: CONVERSATION_PAGE_LIMIT,
            },
            state.clone(),
        )
        .await
        .expect("initial conversation");
        assert_eq!(inbox.rows.len(), 1);
        let incoming = &inbox.rows[0];
        let delivery = incoming.delivery.as_ref().expect("inbound delivery");
        agent_bus_commands::acknowledge_bus_delivery(delivery.id.clone(), 0, state.clone())
            .await
            .expect("acknowledge inbound");
        state
            .set_mailbox_mode_by_human(
                human.clone(),
                bridge.principal_id.clone(),
                MailboxMode::Refuse,
            )
            .await
            .expect("refuse reply recipient");
        let outgoing = agent_bus_commands::send_bus_message(
            SendBusMessageRequest {
                thread_id: bridge.thread_id.clone(),
                recipients: vec![bridge.principal_id.clone()],
                kind: BusMessageKind::ReviewReply,
                body: "outgoing after restart".to_owned(),
                idempotency_key: "restart-reply".to_owned(),
                parent_message_id: Some(incoming.message.id.clone()),
            },
            state.clone(),
        )
        .await
        .expect("outgoing message");
        sql_store.close().await.expect("close first bus SQL store");
        (human, bridge, incoming.message.id.clone(), outgoing.id)
    };
    let app = tauri::test::mock_app();
    let sql_store =
        Arc::new(store::open_app_sql_store(directory.path()).expect("reopened bus SQL store"));
    let service = BusService::new(sql_store.bus().expect("reopened bus store"));
    assert_eq!(service.register_gui_human().await.expect("restored principal"), human);
    assert!(app.manage(service));
    let state = app.state::<BusService>();
    let page = agent_bus_commands::list_bus_inbox(
        BusPageRequest { recipient: human.clone(), after_seq: 0, limit: CONVERSATION_PAGE_LIMIT },
        state.clone(),
    )
    .await
    .expect("restored conversation");
    assert_eq!(page.rows.len(), EXPECTED_CONVERSATION_ROWS);
    assert_eq!(page.rows[0].message.id, incoming_id);
    assert_eq!(page.rows[0].message.body, "incoming after restart");
    assert_eq!(
        page.rows[0].delivery.as_ref().expect("restored inbound delivery").state,
        shared_types::agent_bus::DeliveryState::Acked
    );
    assert_eq!(page.rows[1].message.id, outgoing_id);
    assert_eq!(page.rows[1].message.body, "outgoing after restart");
    assert_eq!(page.rows[1].receipts.len(), 1);
    assert_eq!(page.rows[1].receipts[0].recipient, bridge.principal_id);
    assert_eq!(page.rows[1].receipts[0].state, shared_types::agent_bus::DeliveryState::Refused);
    assert_eq!(page.rows[1].receipts[0].refusal_reason.as_deref(), Some("mailbox_refused"));
    let later = agent_bus_commands::list_bus_inbox(
        BusPageRequest { recipient: human, after_seq: page.rows[0].message.seq, limit: 1 },
        state,
    )
    .await
    .expect("conversation cursor");
    assert_eq!(later.rows.len(), 1);
    assert_eq!(later.rows[0].message.id, outgoing_id);
    assert!(!later.has_more);
}

#[tokio::test]
async fn review_bridge_reuses_persisted_principal_and_thread() {
    let directory = tempfile::TempDir::new().expect("bus test directory");
    let sql_store = Arc::new(store::open_app_sql_store(directory.path()).expect("bus SQL store"));
    let first = BusService::new(sql_store.bus().expect("bus store"));
    let human = first.register_gui_human().await.expect("gui principal");
    let bridge = first.review_bridge("provider/thread-1".to_owned()).await.expect("bridge");
    first
        .set_mailbox_mode_by_human(human.clone(), human.clone(), MailboxMode::Refuse)
        .await
        .expect("persist mode");
    let second = BusService::new(sql_store.bus().expect("bus store"));
    assert_eq!(second.register_gui_human().await.expect("same gui principal"), human);
    assert_eq!(second.gui_mailbox_mode().await.expect("restored mode"), MailboxMode::Refuse);
    assert_eq!(
        second.review_bridge("provider/thread-1".to_owned()).await.expect("same bridge"),
        bridge
    );
}

#[tokio::test]
async fn retention_task_stops_and_joins_on_shutdown() {
    let joined = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&joined);
    let (stop, mut stopped) = tokio::sync::watch::channel(false);
    let handle = tauri::async_runtime::spawn(async move {
        while !*stopped.borrow() {
            if stopped.changed().await.is_err() {
                return;
            }
        }
        observed.store(true, Ordering::SeqCst);
    });
    ngg::retention_task::RetentionTask::new(
        handle,
        stop,
        agent_bus_commands::BUS_RETENTION_TASK_LABEL,
    )
    .stop()
    .await;
    assert!(joined.load(Ordering::SeqCst));
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn retention_task_aborts_after_shutdown_timeout() {
    struct DropSignal {
        entered: tokio::sync::mpsc::UnboundedSender<()>,
        release: std::sync::mpsc::Receiver<()>,
        completed: tokio::sync::mpsc::UnboundedSender<()>,
    }

    impl Drop for DropSignal {
        fn drop(&mut self) {
            assert!(self.entered.send(()).is_ok());
            assert!(self.release.recv().is_ok());
            assert!(self.completed.send(()).is_ok());
        }
    }

    let spawn_pending = || async {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (entered_tx, entered_rx) = tokio::sync::mpsc::unbounded_channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (completed_tx, completed_rx) = tokio::sync::mpsc::unbounded_channel();
        let handle = tauri::async_runtime::spawn(async move {
            let _signal =
                DropSignal { entered: entered_tx, release: release_rx, completed: completed_tx };
            started_tx.send(()).expect("started receiver");
            std::future::pending::<()>().await;
        });
        started_rx.await.expect("retention task started");
        (handle, entered_rx, release_tx, completed_rx)
    };
    let (unjoined_handle, mut unjoined_entered, unjoined_release, mut unjoined_completed) =
        spawn_pending().await;
    unjoined_handle.abort();
    assert_eq!(unjoined_entered.recv().await, Some(()));
    assert!(matches!(
        unjoined_completed.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    assert!(unjoined_release.send(()).is_ok());
    unjoined_handle.await.expect_err("aborted task");
    assert_eq!(unjoined_completed.try_recv(), Ok(()));

    let (handle, mut entered_rx, release, mut completed_rx) = spawn_pending().await;
    let (stop, _) = tokio::sync::watch::channel(false);
    let shutdown = ngg::retention_task::RetentionTask::new(
        handle,
        stop,
        agent_bus_commands::BUS_RETENTION_TASK_LABEL,
    )
    .stop();
    tokio::pin!(shutdown);
    tokio::select! {
        biased;
        () = &mut shutdown => {
            assert!(release.send(()).is_ok());
            panic!("retention shutdown returned before the aborted task finished");
        }
        entered = entered_rx.recv() => assert_eq!(entered, Some(())),
    }
    assert!(matches!(completed_rx.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Empty)));
    assert!(release.send(()).is_ok());
    shutdown.await;
    assert_eq!(completed_rx.try_recv(), Ok(()));
}

#[tokio::test]
async fn both_retention_tasks_are_managed_and_stopped_on_shutdown() {
    let app = tauri::test::mock_app();
    let history_stopped_flag = Arc::new(AtomicBool::new(false));
    let observed_history = Arc::clone(&history_stopped_flag);
    let (history_stop, mut history_receiver) = tokio::sync::watch::channel(false);
    let history_handle = tauri::async_runtime::spawn(async move {
        while !*history_receiver.borrow() {
            if history_receiver.changed().await.is_err() {
                return;
            }
        }
        observed_history.store(true, Ordering::SeqCst);
    });
    let bus_stopped_flag = Arc::new(AtomicBool::new(false));
    let observed_bus = Arc::clone(&bus_stopped_flag);
    let (bus_stop, mut bus_receiver) = tokio::sync::watch::channel(false);
    let bus_handle = tauri::async_runtime::spawn(async move {
        while !*bus_receiver.borrow() {
            if bus_receiver.changed().await.is_err() {
                return;
            }
        }
        observed_bus.store(true, Ordering::SeqCst);
    });
    assert!(app.manage(ngg::retention_task::AgentHistoryRetentionTask(std::sync::Mutex::new(
        Some(ngg::retention_task::RetentionTask::new(
            history_handle,
            history_stop,
            ngg::agent_run_commands::AGENT_HISTORY_RETENTION_TASK_LABEL,
        ))
    ),)));
    assert!(app.manage(ngg::retention_task::AgentBusRetentionTask(std::sync::Mutex::new(Some(
        ngg::retention_task::RetentionTask::new(
            bus_handle,
            bus_stop,
            agent_bus_commands::BUS_RETENTION_TASK_LABEL,
        )
    )),)));
    assert!(app.try_state::<ngg::retention_task::AgentHistoryRetentionTask>().is_some());
    assert!(app.try_state::<ngg::retention_task::AgentBusRetentionTask>().is_some());
    let history = app.state::<ngg::retention_task::AgentHistoryRetentionTask>();
    let history_task = history.0.lock().expect("history task lock").take();
    history_task.expect("history task").stop().await;
    let bus = app.state::<ngg::retention_task::AgentBusRetentionTask>();
    let bus_task = bus.0.lock().expect("bus task lock").take();
    bus_task.expect("bus task").stop().await;
    assert!(history_stopped_flag.load(Ordering::SeqCst));
    assert!(bus_stopped_flag.load(Ordering::SeqCst));
}
