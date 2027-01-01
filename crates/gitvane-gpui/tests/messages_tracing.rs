use std::time::{Duration, SystemTime};

use gitvane_gpui::messages::{Message, MessageCentre, MessageSeverity};
use gitvane_gpui::model::{MessageRow, group_messages};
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
fn a_dismissed_dependency_read_notice_returns_only_when_it_changes(cx: &mut TestAppContext) {
    use gitvane_gpui::messages::MessageKind;
    use gitvane_gpui::model::Notice;
    let messages = cx.new(|_| MessageCentre::new());
    let read = |line: &str| vec![Notice::warning("Unreadable licences", vec![line.to_owned()])];
    let sync = |notices: Vec<Notice>, cx: &mut TestAppContext| {
        messages.update(cx, |messages, cx| {
            let kind = MessageKind::DependencyReadNotice;
            messages.sync_notices("dependencies", kind, None, &notices, cx);
        });
        messages.read_with(cx, |messages, _| messages.entries().len())
    };
    assert_eq!(sync(read("a"), cx), 1);
    messages.update(cx, |messages, cx| {
        let ids: Vec<u64> = messages.entries().iter().map(|entry| entry.id).collect();
        messages.dismiss_entries(&ids, cx);
    });
    assert_eq!(sync(read("a"), cx), 0);
    assert_eq!(sync(read("b"), cx), 1);
    assert_eq!(sync(Vec::new(), cx), 0);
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

#[test]
fn a_paused_automatic_fetch_offers_the_fetch_itself() {
    use crate::{git_fixture::git, repository_mount};
    use gitvane_gpui::copy;
    use gitvane_gpui::model::FetchHistory;
    use std::io::{Read, Write};

    let server = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
    let address = format!("https://{}/absent.git", server.local_addr().expect("address"));
    std::thread::spawn(move || {
        for mut stream in server.incoming().flatten() {
            let mut request = [0_u8; 4096];
            if stream.read(&mut request).is_ok() {
                stream
                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                    .expect("response");
            }
        }
    });
    let directory = tempfile::tempdir().expect("directory");
    let root = directory.path().canonicalize().expect("canonical root");
    let repository = repository_mount::init_repository(&root);
    repository_mount::commit_files(&repository, &[("a.txt".into(), "a\n".into())], "first");
    git(&repository, &["remote", "add", "origin", &address]);
    let tokio = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, _, window, messages) =
        repository_mount::mount_with_messages(&mut cx, &tokio, &root);
    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    let common = repository.join(".git");
    let key = (common, "origin".to_owned());
    view.update(window, |view, cx| {
        cx.default_global::<FetchHistory>().0.entry(key.clone()).or_default().consented = true;
        view.start_automatic_fetch(key.clone(), false, cx);
    });
    repository_mount::wait_until(window, "no way to fetch by hand was offered", |window| {
        messages.read_with(&*window, |messages, _| {
            messages.entries().iter().any(|entry| {
                entry
                    .action
                    .as_ref()
                    .is_some_and(|action| action.label() == copy::FETCH_NOW.as_str())
            })
        })
    });
}

#[test]
fn a_message_repeated_hours_later_is_counted_in_one_row() {
    let message = |id: u64| Message {
        id,
        severity: MessageSeverity::Error,
        at: SystemTime::UNIX_EPOCH + Duration::from_secs(id * 3_600),
        summary: "Fetch failed".to_owned().into(),
        detail: None,
        key: None,
        action: None,
        repository: None,
    };
    let rows = group_messages(&[message(1), message(2), message(3)]);
    assert_eq!(rows.iter().map(MessageRow::count).collect::<Vec<_>>(), [3]);
}
