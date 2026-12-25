use gitvane_core::notifications::{NotificationEvent, NotificationKind, NotificationTarget};
use gitvane_gpui::system_notifications::compose;
use gitvane_gpui::theme;
use workspace_runtime::waiting_tool_calls::DESKTOP_LISTING_LIFETIME;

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
    let hidden = compose(&[event(1)], false, 7).unwrap();
    assert!(!hidden.body.contains(TITLE));
    assert!(hidden.body.contains("owner/project #1"));
    assert!(compose(&[event(1)], true, 7).unwrap().body.contains(TITLE));
}

#[test]
fn several_events_become_one_notification() {
    let events: Vec<_> = (1..=9).map(event).collect();
    let shown = compose(&events, false, 7).unwrap();
    assert_eq!(shown.title.to_string(), "9 updates");
    assert!(shown.body.contains("and 5 more"));
    assert_eq!(shown.tag.to_string(), NotificationTarget::Programmes.tag(7).unwrap());
}

#[test]
fn a_later_group_does_not_replace_the_earlier_one() {
    let first = compose(&[event(1)], false, 1).unwrap();
    let later = compose(&[event(1)], false, 2).unwrap();
    assert_ne!(first.tag, later.tag);
}

#[test]
fn a_waiting_call_stays_listed_on_the_desktop_between_two_notification_scans() {
    let longest_gap = theme::NOTIFICATION_RUN_INTERVAL + theme::NOTIFICATION_TICK;
    assert!(longest_gap > theme::AGENT_RUN_CLOCK_INTERVAL);
    assert!(DESKTOP_LISTING_LIFETIME > longest_gap);
}
