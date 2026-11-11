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

fn emitted_level(severity: MessageSeverity) -> Vec<Level> {
    let captured = CapturedLevels::default();
    let mut cx = TestAppContext::single();
    let messages = cx.new(|_| MessageCentre::new());
    tracing::subscriber::with_default(captured.clone(), || {
        messages.update(&mut cx, |messages, cx| {
            messages.push_severity(severity, "summary", None, None, cx);
        });
    });
    let levels = captured.0.lock().expect("capture lock").clone();
    levels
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
        assert_eq!(emitted_level(severity), vec![*level], "{}", severity.slug());
    }
}
