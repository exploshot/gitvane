use gitvane_core::browser::open;

#[test]
fn browser_rejects_non_web_urls_before_launching() {
    assert!(matches!(open("file:///etc/passwd"), Err(shared_errors::Error::Validation { .. })));
    assert!(matches!(open("javascript:alert(1)"), Err(shared_errors::Error::Validation { .. })));
    assert!(matches!(open("mailto:a@example.com"), Err(shared_errors::Error::Validation { .. })));
    assert!(matches!(open("invalid"), Err(shared_errors::Error::Validation { .. })));
}

#[cfg(target_os = "linux")]
#[test]
fn browser_override_cannot_replace_the_system_opener() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    const URL: &str = "https://example.com/a';&$(false)?q=hello%20world";
    const CHILD: &str = "GITVANE_BROWSER_OVERRIDE_TEST";
    if std::env::var_os(CHILD).is_some() {
        open(URL).expect("system opener");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let system = root.path().join("system");
    let override_marker = root.path().join("override");
    for (name, marker) in [("xdg-open", &system), ("override-opener", &override_marker)] {
        let path = root.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\nprintf '%s' \"$1\" > '{}'\n", marker.display()))
            .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "browser_override_cannot_replace_the_system_opener", "--nocapture"])
        .env(CHILD, "1")
        .env("PATH", root.path())
        .env("BROWSER", root.path().join("override-opener"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(std::fs::read_to_string(system).unwrap(), URL);
    assert!(!override_marker.exists());
}
