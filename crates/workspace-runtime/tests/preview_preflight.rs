use shared_types::preview::PreviewUnavailable;
use workspace_runtime::preview_preflight::{PreviewHostPaths, preview_preflight};

#[test]
fn preflight_checks_real_paths_without_requiring_an_installed_image() {
    let root = tempfile::tempdir().unwrap();
    let host = PreviewHostPaths { app_data: root.path().to_path_buf(), resources: None };
    let failures = preview_preflight(&host);
    assert!(!failures.is_empty());
    assert!(failures.contains(&PreviewUnavailable::Sidecars));
    assert!(!failures.contains(&PreviewUnavailable::GuestImage));
    assert!(!failures.contains(&PreviewUnavailable::GuestImageInvalid));
}
