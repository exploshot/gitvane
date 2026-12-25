use serde_json::json;
use shared_errors::{CompanionRejection, Error};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    RunToolGrant, ToolCallAnswer, ToolCallAnswerer, ToolCallInput, WaitingToolCall,
};
use shared_types::companion::{CompanionCapability, CompanionDevice};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use store::SqlStore;
use workspace_runtime::waiting_tool_calls::{
    CallAnswer, CallWait, DESKTOP_LISTING_LIFETIME, WaitingToolCalls,
};

const PHONE: &str = "phone";
const OTHER_PHONE: &str = "other-phone";
const RUN_BYTE: u8 = 7;
const FENCE: u64 = 1;
const SEQUENCE: u64 = 1;
const HELD_BACK: Duration = Duration::from_millis(100);

struct Fixture {
    store: Arc<SqlStore>,
    waiting: Arc<WaitingToolCalls>,
    _profile: tempfile::TempDir,
}

impl Fixture {
    fn new(phones: &[&str]) -> Self {
        let profile = tempfile::tempdir().expect("profile");
        let store = Arc::new(store::open_app_sql_store(profile.path()).expect("store"));
        for phone in phones {
            let device = CompanionDevice {
                id: (*phone).to_owned(),
                fingerprint: (*phone).to_owned(),
                name: (*phone).to_owned(),
                paired_at_ms: 1,
                last_active_ms: None,
                capabilities: [CompanionCapability::DecideToolCalls].into(),
            };
            store::pair_companion_device(&store, &device).expect("paired phone");
        }
        let waiting = WaitingToolCalls::observing(&store).expect("waiting calls");
        Self { store, waiting, _profile: profile }
    }

    async fn register(&self) -> CallWait {
        let run = AgentRunId::from_bytes([RUN_BYTE; 16]);
        let grant = RunToolGrant::new(run, FENCE, "c".repeat(64), Vec::new(), i64::MAX)
            .expect("tool grant");
        let input: ToolCallInput = serde_json::from_value(
            json!({"name": "commit_diff", "arguments": {"path": "file.txt"}}),
        )
        .expect("tool call");
        self.waiting.register(&grant, SEQUENCE, &input).await.expect("waiting call")
    }

    fn only_call(&self) -> WaitingToolCall {
        let mut calls = self.waiting.list_for_companion().expect("waiting calls");
        assert_eq!(calls.len(), 1);
        calls.remove(0)
    }

    fn withdraw(&self, phone: &str) {
        store::set_companion_capability(
            &self.store,
            phone,
            CompanionCapability::DecideToolCalls,
            false,
        )
        .expect("right withdrawn");
    }
}

fn phone_answer(call: &WaitingToolCall, device: Option<&str>) -> ToolCallAnswer {
    ToolCallAnswer {
        call_id: call.call_id.clone(),
        argument_sha256: call.argument_sha256.clone(),
        approve: true,
        by: ToolCallAnswerer::Phone,
        device: device.map(str::to_owned),
    }
}

fn refusal(answered: Result<(), Error>) -> CompanionRejection {
    match answered {
        Err(Error::Companion { reason }) => reason,
        other => panic!("the answer was not refused: {other:?}"),
    }
}

#[tokio::test]
async fn only_a_phone_that_still_has_the_right_answers_and_a_refused_answer_leaves_the_call() {
    let fixture = Fixture::new(&[PHONE, OTHER_PHONE]);
    let mut wait = fixture.register().await;
    let call = fixture.only_call();
    fixture.withdraw(PHONE);

    let withdrawn = fixture.waiting.answer(phone_answer(&call, Some(PHONE))).await;
    assert_eq!(refusal(withdrawn), CompanionRejection::CapabilityMissing);
    let unpaired = fixture.waiting.answer(phone_answer(&call, Some("stranger"))).await;
    assert_eq!(refusal(unpaired), CompanionRejection::NotPaired);
    let desktop_with_device =
        ToolCallAnswer { by: ToolCallAnswerer::App, ..phone_answer(&call, Some(OTHER_PHONE)) };
    let mixed = fixture.waiting.answer(desktop_with_device).await;
    assert_eq!(refusal(mixed), CompanionRejection::MalformedRequest);
    assert!(matches!(wait.answer_within(Duration::ZERO).await, Ok(CallAnswer::Pending)));

    fixture.waiting.answer(phone_answer(&call, Some(OTHER_PHONE))).await.expect("approved");
    let answered = wait.answer_within(Duration::ZERO).await.expect("answer");
    assert!(matches!(answered, CallAnswer::Approved(_, ToolCallAnswerer::Phone)));
}

#[tokio::test]
async fn an_answer_written_without_a_device_counts_for_the_desktop_only() {
    let fixture = Fixture::new(&[PHONE]);
    let mut wait = fixture.register().await;
    let call = fixture.only_call();
    let written = |by: &str| {
        serde_json::from_value::<ToolCallAnswer>(json!({
            "callId": call.call_id, "argumentSha256": call.argument_sha256,
            "approve": true, "by": by
        }))
        .expect("answer without a device")
    };

    let phone = fixture.waiting.answer(written("phone")).await;
    assert_eq!(refusal(phone), CompanionRejection::MalformedRequest);
    fixture.waiting.answer(written("app")).await.expect("desktop answer");
    let answered = wait.answer_within(Duration::ZERO).await.expect("answer");
    assert!(matches!(answered, CallAnswer::Approved(_, ToolCallAnswerer::App)));
}

#[tokio::test(start_paused = true)]
async fn a_desktop_that_stopped_listing_the_call_no_longer_keeps_it_waiting() {
    let fixture = Fixture::new(&[PHONE]);
    let mut wait = fixture.register().await;
    assert_eq!(fixture.waiting.list().expect("desktop listing").len(), 1);
    fixture.withdraw(PHONE);
    tokio::time::advance(DESKTOP_LISTING_LIFETIME / 2).await;
    assert!(matches!(wait.answer_within(Duration::ZERO).await, Ok(CallAnswer::Pending)));

    assert_eq!(fixture.waiting.list().expect("second desktop listing").len(), 1);
    tokio::time::advance(DESKTOP_LISTING_LIFETIME / 2).await;
    assert!(matches!(wait.answer_within(Duration::ZERO).await, Ok(CallAnswer::Pending)));

    tokio::time::advance(DESKTOP_LISTING_LIFETIME).await;
    assert!(matches!(wait.answer_within(Duration::ZERO).await, Ok(CallAnswer::Unavailable)));
}

#[test]
fn the_rights_are_read_on_the_blocking_pool_and_not_while_the_calls_are_locked() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .max_blocking_threads(1)
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let fixture = Fixture::new(&[PHONE]);
        let mut wait = fixture.register().await;
        let (release, released) = mpsc::channel::<()>();
        let occupied = tokio::task::spawn_blocking(move || released.recv());

        let early = tokio::time::timeout(HELD_BACK, wait.answer_within(Duration::ZERO)).await;
        assert!(early.is_err(), "the rights were read on the async worker");
        fixture.only_call();

        release.send(()).expect("blocking thread waits");
        occupied.await.expect("blocking thread").expect("release");
        assert!(matches!(wait.answer_within(Duration::ZERO).await, Ok(CallAnswer::Pending)));
    });
}
