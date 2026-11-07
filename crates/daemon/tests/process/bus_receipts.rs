use super::profile_writers::{
    READY_MARKER, Writers, collect_outputs, now_micros, p99, record, release_writers, spawn_child,
    wait_until_ready,
};
use super::setup;
use shared_errors::Error;
use shared_types::agent_bus::{BusDeliveryId, BusPageRequest, BusPrincipalId, DeliveryState};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use store::SqlStore;
use tokio::sync::watch;
use workspace_runtime::agent_bus::{BUS_MAX_PAGE, BusReconcileReport, BusService};

const CHILD_TEST_NAME: &str = "bus_receipts::bus_receipt_child";
const CHILD_DATA_DIR_ENV: &str = "GITVANE_TEST_BUS_RECEIPT_DATA_DIR";
const CHILD_MODE_ENV: &str = "GITVANE_TEST_BUS_RECEIPT_MODE";
const RECEIPT_MODE: &str = "receipts";
const REPOSITORY_MODE: &str = "repositories";
const ACK_PREFIX: &str = "bus-receipt-ack";
const DATA_DIRECTORY: &str = "app-data";
const REVIEW_REF: &str = "bus-receipts-review";
const COMMENT_PREFIX: &str = "bus-receipt-comment";
const COMMENT_BODY: &str = "bus receipt body";
const REPOSITORY_PREFIX: &str = "bus-receipts";
const RECEIPT_COUNT: usize = 20;
const REPOSITORY_WRITES: usize = 10;
const INITIAL_AFTER_SEQ: i64 = 0;
const INITIAL_PROFILE_REVISION: u64 = 0;
const POLLS_AFTER_CHILD_EXIT: u64 = 2;
const WATCHER_FAULTS: u32 = 4;
const FIRST_POLL: u64 = 1;
const INITIAL_REPORTS: usize = 0;
const BUS_CROSS_PROCESS_WAKE_BOUND: Duration = Duration::from_secs(2);
const CHILD_DEADLINE: Duration = Duration::from_secs(60);

async fn gui_bus(data: &Path) -> (Arc<SqlStore>, BusService, BusPrincipalId) {
    let store = Arc::new(store::open_app_sql_store(data).expect("gui store"));
    let bus = BusService::new(store.bus().expect("gui bus"));
    let human = bus.register_gui_human().await.expect("gui human");
    for comment in 0..RECEIPT_COUNT {
        bus.bridge_review_comment(
            REVIEW_REF.to_owned(),
            format!("{COMMENT_PREFIX}-{comment}"),
            COMMENT_BODY.to_owned(),
        )
        .await
        .expect("review comment delivered");
    }
    (store, bus, human)
}

fn page_request(human: &BusPrincipalId) -> BusPageRequest {
    BusPageRequest { recipient: human.clone(), after_seq: INITIAL_AFTER_SEQ, limit: BUS_MAX_PAGE }
}

fn spawn_bus_child(data: &Path, mode: &str) -> Writers {
    Writers(vec![spawn_child(
        CHILD_TEST_NAME,
        &[(CHILD_DATA_DIR_ENV, data.as_os_str()), (CHILD_MODE_ENV, OsStr::new(mode))],
    )])
}

fn remaining(deadline: Instant) -> Duration {
    deadline.checked_duration_since(Instant::now()).expect("deadline not yet reached")
}

async fn wake(changes: &mut watch::Receiver<u64>, deadline: Instant) {
    tokio::time::timeout(remaining(deadline), changes.changed())
        .await
        .expect("recipient woke before the deadline")
        .expect("recipient revision open");
}

async fn profile_revision_above(
    profile: &mut watch::Receiver<u64>,
    floor: u64,
    deadline: Instant,
) -> u64 {
    *tokio::time::timeout(remaining(deadline), profile.wait_for(|revision| *revision > floor))
        .await
        .expect("profile revision advanced before the deadline")
        .expect("profile revision open")
}

async fn polls_reach(polls: &mut watch::Receiver<u64>, floor: u64, deadline: Instant) {
    tokio::time::timeout(remaining(deadline), polls.wait_for(|count| *count >= floor))
        .await
        .expect("watcher polled before the deadline")
        .expect("watcher polls open");
}

async fn reconciled_through(
    reconciled: &mut watch::Receiver<u64>,
    revision: u64,
    deadline: Instant,
) {
    tokio::time::timeout(remaining(deadline), reconciled.wait_for(|done| *done >= revision))
        .await
        .expect("reconcile completed before the deadline")
        .expect("reconciled revision open");
}

async fn reports_above(reports: &mut watch::Receiver<usize>, floor: usize, deadline: Instant) {
    tokio::time::timeout(remaining(deadline), reports.wait_for(|count| *count > floor))
        .await
        .expect("failure reported before the deadline")
        .expect("report count open");
}

async fn watcher_status(
    status: &mut watch::Receiver<Result<(), Error>>,
    failed: bool,
    deadline: Instant,
) {
    tokio::time::timeout(remaining(deadline), status.wait_for(|state| state.is_err() == failed))
        .await
        .expect("watcher status settled before the deadline")
        .expect("watcher status open");
}

fn counting_report() -> (watch::Receiver<usize>, BusReconcileReport) {
    let (count, reports) = watch::channel(INITIAL_REPORTS);
    let report: BusReconcileReport = Arc::new(move |_error: &Error| {
        count.send_modify(|reports| *reports += 1);
    });
    (reports, report)
}

async fn observe_acks(
    bus: &BusService,
    human: &BusPrincipalId,
    changes: &mut watch::Receiver<u64>,
    expected: usize,
    deadline: Instant,
) -> HashMap<BusDeliveryId, u128> {
    let mut observed: HashMap<BusDeliveryId, u128> = HashMap::new();
    while observed.len() < expected {
        wake(changes, deadline).await;
        let rows = bus.page(human.clone(), page_request(human)).await.expect("page").rows;
        let seen = now_micros();
        for row in rows.into_iter().filter(|row| row.state == DeliveryState::Acked) {
            observed.entry(row.id).or_insert(seen);
        }
    }
    observed
}

fn parse_acks(outputs: &[String]) -> HashMap<BusDeliveryId, u128> {
    outputs
        .iter()
        .flat_map(|output| output.lines())
        .filter_map(|line| line.strip_prefix(ACK_PREFIX))
        .map(|fields| {
            let (id, started) = fields.trim().split_once(' ').expect("ack report fields");
            (BusDeliveryId(id.to_owned()), started.parse().expect("ack start micros"))
        })
        .collect()
}

fn announce_ready_and_wait_for_start() {
    println!("{READY_MARKER}");
    std::io::stdout().flush().expect("ready flush");
    let mut signal = String::new();
    std::io::stdin().read_line(&mut signal).expect("start signal");
}

#[tokio::test]
async fn bus_receipt_child() {
    let Some(data) = std::env::var_os(CHILD_DATA_DIR_ENV) else {
        return;
    };
    let data = Path::new(&data);
    let mode = std::env::var(CHILD_MODE_ENV).expect("child mode");
    if mode == REPOSITORY_MODE {
        let peer = store::open_peer_sql_store(data).expect("peer store");
        announce_ready_and_wait_for_start();
        for write in 0..REPOSITORY_WRITES {
            peer.upsert_repository(record(REPOSITORY_PREFIX, write))
                .await
                .expect("repository write committed");
        }
        return;
    }
    assert_eq!(mode, RECEIPT_MODE);
    let peer = Arc::new(store::open_cli_bus_sql_store(data).expect("peer bus store"));
    let bus = BusService::new(peer.bus().expect("peer bus"));
    let human = bus.register_gui_human().await.expect("gui human");
    let page = bus.page(human.clone(), page_request(&human)).await.expect("pending page");
    let mut claims = Vec::with_capacity(page.rows.len());
    for row in page.rows {
        let delivery = bus.read_gui_delivery(row.id).await.expect("delivery read");
        claims.push((delivery.id, delivery.claim_generation));
    }
    announce_ready_and_wait_for_start();
    for (id, claim_generation) in claims {
        let started = now_micros();
        bus.ack_gui_delivery(id.clone(), claim_generation).await.expect("gui ack committed");
        println!("{ACK_PREFIX} {} {started}", id.0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn peer_process_receipts_wake_the_subscribed_gui_recipient_within_the_bound() {
    let root = setup();
    let data = root.path().join(DATA_DIRECTORY);
    let (_store, bus, human) = gui_bus(&data).await;
    let expected = bus.page(human.clone(), page_request(&human)).await.expect("page").rows.len();
    assert!(expected > 0, "no delivery to acknowledge");
    assert_eq!(expected, RECEIPT_COUNT);

    let deadline = Instant::now() + CHILD_DEADLINE;
    let mut children = spawn_bus_child(&data, RECEIPT_MODE);
    wait_until_ready(&mut children, deadline);
    let (subscription, mut changes, _stopped) =
        bus.subscribe_recipient(human.clone(), INITIAL_AFTER_SEQ).expect("subscription");
    let (_reports, report) = counting_report();
    let mut reconciler = bus.spawn_cross_process_reconciler(report).expect("reconciler");
    release_writers(&mut children);

    let observed = observe_acks(&bus, &human, &mut changes, expected, deadline).await;

    let acks = parse_acks(&collect_outputs(&mut children, deadline));
    assert_eq!(acks.len(), expected);
    assert_eq!(observed.len(), expected);
    let mut latencies: Vec<Duration> = acks
        .iter()
        .map(|(id, started)| {
            let seen = observed.get(id).expect("ack observed by the parent");
            let micros = seen.checked_sub(*started).expect("observed after the ack started");
            Duration::from_micros(u64::try_from(micros).expect("latency fits micros"))
        })
        .collect();
    assert_eq!(latencies.len(), expected);
    let slowest_percentile = p99(&mut latencies);
    assert!(
        slowest_percentile <= BUS_CROSS_PROCESS_WAKE_BOUND,
        "cross-process wake p99 {slowest_percentile:?} exceeds {BUS_CROSS_PROCESS_WAKE_BOUND:?}"
    );
    reconciler.stop().await.expect("reconciler stopped");
    bus.unsubscribe(subscription.subscription_id).expect("unsubscribed");
}

#[tokio::test(flavor = "multi_thread")]
async fn peer_process_repository_writes_never_wake_the_subscribed_gui_recipient() {
    let root = setup();
    let data = root.path().join(DATA_DIRECTORY);
    let (store, bus, human) = gui_bus(&data).await;
    let deadline = Instant::now() + CHILD_DEADLINE;
    let mut profile = store.profile_changes();
    let mut polls = store.profile_change_polls_for_test();
    let mut reconciled = bus.reconciled_profile_revisions_for_test();
    let (subscription, mut changes, _stopped) =
        bus.subscribe_recipient(human.clone(), INITIAL_AFTER_SEQ).expect("subscription");
    let (_reports, report) = counting_report();
    let mut reconciler = bus.spawn_cross_process_reconciler(report).expect("reconciler");
    wake(&mut changes, deadline).await;
    let first = profile_revision_above(&mut profile, INITIAL_PROFILE_REVISION, deadline).await;
    reconciled_through(&mut reconciled, first, deadline).await;
    let baseline = *changes.borrow_and_update();
    let profile_before = *profile.borrow_and_update();

    let mut children = spawn_bus_child(&data, REPOSITORY_MODE);
    wait_until_ready(&mut children, deadline);
    release_writers(&mut children);
    collect_outputs(&mut children, deadline);
    let profile_after = profile_revision_above(&mut profile, profile_before, deadline).await;
    let exited_at = *polls.borrow_and_update();
    polls_reach(&mut polls, exited_at + POLLS_AFTER_CHILD_EXIT, deadline).await;
    let quiet_revision = *profile.borrow_and_update();
    reconciled_through(&mut reconciled, quiet_revision, deadline).await;

    let written = store
        .list_repositories()
        .await
        .expect("repositories listed")
        .iter()
        .filter(|row| row.display_name.starts_with(REPOSITORY_PREFIX))
        .count();
    assert!(written > 0, "child wrote no repository");
    assert_eq!(written, REPOSITORY_WRITES);
    assert!(profile_after > profile_before);
    assert!(quiet_revision >= profile_after);
    assert!(!changes.has_changed().expect("recipient revision open"));
    assert_eq!(*changes.borrow(), baseline);
    reconciler.stop().await.expect("reconciler stopped");
    bus.unsubscribe(subscription.subscription_id).expect("unsubscribed");
}

#[tokio::test(flavor = "multi_thread")]
async fn peer_process_receipts_keep_waking_after_transient_watcher_and_reconcile_faults() {
    let root = setup();
    let data = root.path().join(DATA_DIRECTORY);
    let (store, bus, human) = gui_bus(&data).await;
    let expected = bus.page(human.clone(), page_request(&human)).await.expect("page").rows.len();
    assert!(expected > 0, "no delivery to acknowledge");
    assert_eq!(expected, RECEIPT_COUNT);

    let deadline = Instant::now() + CHILD_DEADLINE;
    let mut children = spawn_bus_child(&data, RECEIPT_MODE);
    wait_until_ready(&mut children, deadline);
    let mut profile = store.profile_changes();
    let mut status = store.profile_change_status();
    let mut polls = store.profile_change_polls_for_test();
    let mut reconciled = bus.reconciled_profile_revisions_for_test();
    store.fail_next_profile_change_polls_for_test(WATCHER_FAULTS);
    let (mut reports, report) = counting_report();
    let mut reconciler = bus.spawn_cross_process_reconciler(report).expect("reconciler");

    let (failing, _, _) = bus
        .subscribe_recipient(human.clone(), INITIAL_AFTER_SEQ)
        .expect("subscription while the watcher fails");
    polls_reach(&mut polls, FIRST_POLL, deadline).await;
    assert!(status.borrow().is_err(), "injected watcher fault not observed");
    bus.unsubscribe(failing.subscription_id).expect("unsubscribed while the watcher fails");
    let (subscription, mut changes, _stopped) = bus
        .subscribe_recipient(human.clone(), INITIAL_AFTER_SEQ)
        .expect("resubscription while the watcher fails");
    reports_above(&mut reports, INITIAL_REPORTS, deadline).await;

    watcher_status(&mut status, false, deadline).await;
    polls_reach(&mut polls, u64::from(WATCHER_FAULTS) + FIRST_POLL, deadline).await;
    let recovered = profile_revision_above(&mut profile, INITIAL_PROFILE_REVISION, deadline).await;
    reconciled_through(&mut reconciled, recovered, deadline).await;
    let watcher_reports = *reports.borrow_and_update();

    bus.fail_next_pending_delivery_read_for_test();
    release_writers(&mut children);
    let observed = observe_acks(&bus, &human, &mut changes, expected, deadline).await;
    let acks = parse_acks(&collect_outputs(&mut children, deadline));
    assert_eq!(acks.len(), expected);
    assert_eq!(observed.len(), expected);
    assert!(acks.keys().all(|id| observed.contains_key(id)));
    reports_above(&mut reports, watcher_reports, deadline).await;
    reconciler.stop().await.expect("reconciler stopped");
    bus.unsubscribe(subscription.subscription_id).expect("unsubscribed");
}
