use gitvane_core::dependency_local::require_online_with_host;
use shared_types::DependencyInsightSettings;

#[test]
fn online_scan_requires_a_host_grant_or_persisted_network_setting() {
    let mut settings = DependencyInsightSettings {
        online_scan_enabled: true,
        ..DependencyInsightSettings::default()
    };
    assert!(require_online_with_host(&settings, false).is_err());
    assert!(require_online_with_host(&settings, true).is_ok());

    settings.offline_only = false;
    assert!(require_online_with_host(&settings, false).is_ok());

    settings.online_scan_enabled = false;
    assert!(require_online_with_host(&settings, true).is_err());
}
