use std::sync::{Arc, Mutex};

use gitvane_gpui::messages::{MESSAGES_TARGET, MessageCentre, MessageSeverity};
use gpui::{AppContext, TestAppContext};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

#[derive(Clone, Default)]
struct CapturedLevels(Arc<Mutex<Vec<Level>>>);

impl Subscriber for CapturedLevels {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == MESSAGES_TARGET
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        self.0.lock().expect("capture lock").push(*event.metadata().level());
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

fn emitted_levels(severity: MessageSeverity) -> Vec<Level> {
    let captured = CapturedLevels::default();
    let mut cx = TestAppContext::single();
    let messages = cx.new(|_| MessageCentre::new());
    tracing::subscriber::with_default(captured.clone(), || {
        messages.update(&mut cx, |messages, cx| {
            messages.push_severity(severity, "summary", None, None, cx);
        });
    });
    captured.0.lock().expect("capture lock").clone()
}

#[test]
fn each_severity_logs_at_its_tracing_level() {
    let expected = [
        (MessageSeverity::Error, Level::ERROR),
        (MessageSeverity::Warning, Level::WARN),
        (MessageSeverity::Info, Level::INFO),
    ];
    assert_eq!(expected.len(), MessageSeverity::ALL.len());
    for severity in MessageSeverity::ALL {
        let (_, level) =
            expected.iter().find(|(candidate, _)| *candidate == severity).expect("severity mapped");
        assert_eq!(emitted_levels(severity), vec![*level], "{}", severity.slug());
    }
}

#[gpui::test]
fn team_sync_failures_dismiss_resolved_peers_and_bound_changing_details(cx: &mut TestAppContext) {
    use gitvane_core::team_document_endpoint::TeamDocumentFailure;
    use gitvane_gpui::messages::MessageKind;
    use shared_errors::{Error, TransportCause};
    use team_docs::DeviceId;
    let messages = cx.new(|_| MessageCentre::new());
    let failure = |peer, detail: &str| TeamDocumentFailure {
        peer: Some(DeviceId::from_bytes([peer; 32])),
        error: Error::Transport {
            host: detail.to_owned(),
            username: None,
            cause: TransportCause::TimedOut,
        },
    };
    for (failures, expected) in [
        (vec![failure(1, "A:1000")], 1),
        (vec![failure(1, "A:1001"), failure(2, "B:2000")], 2),
        (vec![failure(2, "B:2001")], 1),
        (vec![failure(2, "B:2002")], 1),
        (vec![], 0),
    ] {
        messages.update(cx, |messages, cx| {
            messages.report_failures(
                "programme-sync",
                MessageKind::TeamDocumentSyncFailed,
                "Sync failed",
                &failures,
                cx,
            );
        });
        assert_eq!(messages.read_with(cx, |messages, _| messages.entries().len()), expected);
        messages.read_with(cx, |messages, _| {
            for entry in messages.entries() {
                let key = entry.key.as_ref().unwrap();
                let code = key.code.as_ref().unwrap();
                assert!(failures.iter().any(|failure| *code
                    == format!("{}:{}", failure.error.code(), failure.peer.unwrap().to_hex())));
            }
        });
    }
}
