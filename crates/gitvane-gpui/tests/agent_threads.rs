use gitvane_gpui::model::{AgentChannelsModel, RunBusSnapshot};
use shared_types::AgentRunId;
use shared_types::agent_bus::{
    BusConversationEntry, BusMessage, BusMessageId, BusMessageKind, BusPrincipalId, BusProvenance,
    BusThreadId,
};

fn entry(thread: &str, seq: i64) -> BusConversationEntry {
    BusConversationEntry {
        message: BusMessage {
            seq,
            id: BusMessageId(seq.to_string()),
            thread_id: BusThreadId(thread.to_owned()),
            sender: BusPrincipalId("human".to_owned()),
            provenance: BusProvenance::Human,
            kind: BusMessageKind::Note,
            body: thread.to_owned(),
            sent_at_ms: seq,
        },
        review_ref: None,
        delivery: None,
        receipts: Vec::new(),
    }
}

#[test]
fn show_thread_filters_and_plain_open_of_same_run_clears_the_filter() {
    let run = AgentRunId::from_bytes([1; 16]);
    let thread = BusThreadId("review".to_owned());
    let mut model = AgentChannelsModel::default();
    model.show_thread(run, thread.clone());
    model.bus.begin(run);
    model.bus.apply(
        Some(run),
        run,
        Some(RunBusSnapshot {
            mailboxes: Vec::new(),
            conversation: vec![entry("steer", 1), entry(&thread.0, 2)],
            more_conversation: false,
            held: Vec::new(),
            more_held: false,
        }),
    );
    assert_eq!(model.bus_snapshot().expect("loaded").conversation.len(), 2);
    model.ensure_run(run);
    let threads = model.threads();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].entries[0].message.thread_id, thread);
    model.open(run);
    assert!(!model.thread_selected());
    assert_eq!(model.threads().len(), 2);
}
