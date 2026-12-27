use gitvane_gpui::messages::MessageCentre;
use gpui::{AppContext, TestAppContext};

#[gpui::test]
fn resolved_saved_rejections_dismiss_their_keyed_toast(cx: &mut TestAppContext) {
    use gitvane_gpui::model::{SavedPullRequests, SavedSnapshot};
    use shared_types::pull_request_inbox::SavedPrInboxFilterRejectionDto;
    use shared_types::saved_pr_view_ipc::{SavedPrViewOrigin, SavedPrViewRejectionReason};

    let mut saved = SavedPullRequests::default();
    let rejected = SavedSnapshot {
        rejected_filters: vec![SavedPrInboxFilterRejectionDto {
            id: "filter".to_owned(),
            name: "broken".to_owned(),
            sort_order: 0,
            origin: SavedPrViewOrigin::Custom,
            reason: SavedPrViewRejectionReason::Undecodable { detail: "invalid JSON".to_owned() },
        }],
        ..SavedSnapshot::default()
    };
    cx.update(gpui_component::init);
    let (messages, window) = cx.add_window_view(|_, _| MessageCentre::new());
    for (snapshot, expected) in [
        (rejected.clone(), 1),
        (rejected.clone(), 1),
        (SavedSnapshot::default(), 0),
        (rejected.clone(), 1),
    ] {
        let notices = saved.apply_snapshot(snapshot);
        messages.update(window, |messages, cx| messages.report_saved_rejections(&notices, cx));
        assert_eq!(messages.read_with(window, |messages, _| messages.entries().len()), expected);
        crate::support::redraw(window);
        assert_eq!(
            crate::support::bounds(
                window,
                gitvane_gpui::element_ids::MESSAGE_TOAST_SELECTOR.to_owned()
            )
            .is_some(),
            expected > 0
        );
    }
    let notices = saved.apply_snapshot(rejected);
    messages.update(window, |messages, cx| {
        let ids: Vec<u64> = messages.entries().iter().map(|entry| entry.id).collect();
        messages.dismiss_entries(&ids, cx);
        messages.report_saved_rejections(&notices, cx);
        assert!(messages.entries().is_empty());
    });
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

#[test]
fn a_toast_button_may_change_the_messages_it_belongs_to() {
    use crate::{click_support::click, support};
    use gitvane_gpui::element_ids::toast_action_selector;
    use gitvane_gpui::messages::{ToastAction, automatic_fetch_key};
    use std::path::Path;

    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (messages, window) = cx.add_window_view(|_, _| MessageCentre::new());
    let key = automatic_fetch_key(Path::new("/repository/.git"), "origin");
    let (target, answered) = (messages.clone(), key.clone());
    let answer = ToastAction::new("Answer", move |_, cx| {
        target.update(cx, |messages, cx| messages.dismiss_key(&answered, cx));
    });
    messages.update(window, |messages, cx| {
        messages.ask(key, "Question?".to_owned(), "Detail".to_owned(), answer, cx);
    });
    support::redraw(window);
    let id = messages.read_with(window, |messages, _| messages.entries()[0].id);
    click(window, toast_action_selector(id));
    assert!(messages.read_with(window, |messages, _| messages.entries().is_empty()));
}
