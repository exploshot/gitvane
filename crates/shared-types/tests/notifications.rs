use shared_types::durable::AppSettings;
use shared_types::notifications::{NotificationSettings, minute_of_day};

#[test]
fn settings_written_before_notifications_load_with_everything_off() {
    let mut written = serde_json::to_value(AppSettings::default()).unwrap();
    assert!(written.as_object_mut().unwrap().remove("notifications").is_some());
    let loaded: AppSettings = serde_json::from_value(written).unwrap();
    assert_eq!(loaded.notifications, NotificationSettings::default());
    assert!(!loaded.notifications.any_enabled());
}

#[test]
fn only_clock_times_are_accepted() {
    assert_eq!(minute_of_day("00:00").unwrap(), 0);
    assert_eq!(minute_of_day("23:59").unwrap(), 23 * 60 + 59);
    for text in ["", "24:00", "12:60", "7", "aa:bb"] {
        assert!(minute_of_day(text).is_err(), "{text}");
    }
}
