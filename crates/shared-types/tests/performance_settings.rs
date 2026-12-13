use shared_types::durable::MIN_OFFLINE_QUOTA_BYTES;
use shared_types::{KeyboardSettings, PerformanceSettings};

#[test]
fn performance_settings_validate_every_range() {
    let defaults = PerformanceSettings::default();
    assert!(defaults.validate().is_ok());
    let mut invalid = defaults.clone();
    invalid.graph_page_size = 0;
    assert!(invalid.validate().is_err());
    invalid = defaults.clone();
    invalid.graph_node_limit = u32::MAX;
    assert!(invalid.validate().is_err());
    invalid = defaults.clone();
    invalid.refresh_interval_ms = 0;
    assert!(invalid.validate().is_err());
    invalid = defaults.clone();
    invalid.reconciliation_interval_ms = u32::MAX;
    assert!(invalid.validate().is_err());
    invalid = defaults;
    invalid.offline_quota_bytes = MIN_OFFLINE_QUOTA_BYTES - 1;
    assert!(invalid.validate().is_err());
    invalid.offline_quota_bytes = MIN_OFFLINE_QUOTA_BYTES;
    assert!(invalid.validate().is_ok());
    assert_eq!(PerformanceSettings::default().offline_quota_bytes, MIN_OFFLINE_QUOTA_BYTES);
}

#[test]
fn keyboard_settings_reject_unknown_ids_and_invalid_chords() {
    let mut settings = KeyboardSettings::default();
    settings.bindings.insert("repo-fetch".to_owned(), "Mod+Alt+KeyY".to_owned());
    assert!(settings.validate().is_ok());
    settings.bindings.insert("unknown-shortcut".to_owned(), "Mod+KeyF".to_owned());
    assert!(settings.validate().is_err());
    settings.bindings.remove("unknown-shortcut");
    settings.bindings.insert("repo-fetch".to_owned(), "Mod++".to_owned());
    assert!(settings.validate().is_err());
    settings.bindings.insert("repo-fetch".to_owned(), "Mod+Alt+KeyY".to_owned());
    settings.bindings.insert("repo-pull".to_owned(), "Mod+Alt+KeyY".to_owned());
    assert!(settings.validate().is_err());
}

#[test]
fn keyboard_settings_accept_rebound_zoom_shortcuts() {
    let zoom_ids = ["workspace-zoom-in", "workspace-zoom-out", "workspace-zoom-reset"];
    let chords = ["Mod+Shift+Equal", "Mod+Shift+Minus", "Mod+Shift+Digit0"];
    let mut settings = KeyboardSettings::default();
    for (id, chord) in zoom_ids.iter().zip(chords) {
        settings.bindings.insert((*id).to_owned(), chord.to_owned());
    }
    assert_eq!(settings.bindings.len(), zoom_ids.len());
    assert!(settings.validate().is_ok());
}
