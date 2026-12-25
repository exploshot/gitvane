use gitvane_core::notifications::{NotificationEvent, NotificationKind, NotificationTarget};
use gitvane_gpui::system_notifications::compose;

const TITLE: &str = "Secret title";

fn event(number: u64) -> NotificationEvent {
    NotificationEvent {
        kind: NotificationKind::ChecksFailed,
        repository: Some("owner/project".to_owned()),
        number: Some(number),
        title: Some(TITLE.to_owned()),
        target: NotificationTarget::Programmes,
    }
}

#[test]
fn a_title_is_shown_only_when_allowed() {
    let hidden = compose(&[event(1)], false).unwrap();
    assert!(!hidden.body.contains(TITLE));
    assert!(hidden.body.contains("owner/project #1"));
    assert!(compose(&[event(1)], true).unwrap().body.contains(TITLE));
}

#[test]
fn several_events_become_one_notification() {
    let events: Vec<_> = (1..=9).map(event).collect();
    let shown = compose(&events, false).unwrap();
    assert_eq!(shown.title.to_string(), "9 updates");
    assert!(shown.body.contains("and 5 more"));
    assert_eq!(shown.tag.to_string(), NotificationTarget::Programmes.tag().unwrap());
}
