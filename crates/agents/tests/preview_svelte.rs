use std::fs;

use agents::microvm::preview_svelte::prepare_svelte_preview;

const PACKAGE: &str =
    r#"{"devDependencies":{"svelte":"^5.0.0","@sveltejs/vite-plugin-svelte":"^4.0.0"}}"#;
const CONFIG: &str = "export default { plugins: [] }\n";

fn fixture_file(project: &str, name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(project)
        .join(name);
    fs::read_to_string(path).expect("fixture file")
}

#[test]
fn svelte_preview_setup_wraps_only_the_isolated_project_config() {
    let guest = tempfile::tempdir().expect("guest directory");
    let config = fixture_file("preview_svelte_v4", "vite.config.js");
    fs::write(guest.path().join("package.json"), fixture_file("preview_svelte_v4", "package.json"))
        .expect("package");
    fs::write(guest.path().join("vite.config.js"), &config).expect("config");
    assert!(prepare_svelte_preview(guest.path()).expect("setup"));
    assert_eq!(
        fs::read_to_string(guest.path().join("vite.config.gitvane-original.js"))
            .expect("original config"),
        config
    );
    let wrapper = fs::read_to_string(guest.path().join("vite.config.js")).expect("wrapper");
    assert!(wrapper.contains("svelte-plugin.mjs"));
    assert!(wrapper.contains("vite.config.gitvane-original.js"));
    let files = fs::read_dir(guest.path().join("gitvane-preview-adapter"))
        .expect("adapter directory")
        .collect::<std::io::Result<Vec<_>>>()
        .expect("adapter files");
    assert!(!files.is_empty());
    assert_eq!(files.len(), 2);
    let plugin = fs::read_to_string(guest.path().join("gitvane-preview-adapter/svelte-plugin.mjs"))
        .expect("plugin");
    assert!(plugin.contains("apply: 'serve'"));
}

#[test]
fn sveltekit_fixture_uses_the_same_guest_only_adapter() {
    let guest = tempfile::tempdir().expect("guest directory");
    let config = fixture_file("preview_svelte_kit5", "vite.config.js");
    let template = fixture_file("preview_svelte_kit5", "src/app.html");
    fs::write(
        guest.path().join("package.json"),
        fixture_file("preview_svelte_kit5", "package.json"),
    )
    .expect("package");
    fs::write(guest.path().join("vite.config.js"), &config).expect("config");
    fs::create_dir(guest.path().join("src")).expect("source directory");
    fs::write(guest.path().join("src/app.html"), &template).expect("template");
    assert!(prepare_svelte_preview(guest.path()).expect("setup"));
    assert_eq!(fs::read_to_string(guest.path().join("vite.config.js")).expect("config"), config);
    let updated = fs::read_to_string(guest.path().join("src/app.html")).expect("template");
    assert!(updated.contains("/gitvane-preview-adapter/svelte-adapter.js"));
    assert!(updated.contains("%sveltekit.body%"));
    assert!(guest.path().join("static/gitvane-preview-adapter/svelte-adapter.js").is_file());
    assert!(fixture_file("preview_svelte_kit5", "src/routes/+page.svelte").contains("<Item"));
}

#[test]
fn svelte_five_vite_fixture_uses_the_guest_adapter() {
    let guest = tempfile::tempdir().expect("guest directory");
    let config = fixture_file("preview_svelte_vite5", "vite.config.js");
    fs::write(
        guest.path().join("package.json"),
        fixture_file("preview_svelte_vite5", "package.json"),
    )
    .expect("package");
    fs::write(guest.path().join("vite.config.js"), &config).expect("config");
    assert!(prepare_svelte_preview(guest.path()).expect("setup"));
    assert_eq!(
        fs::read_to_string(guest.path().join("vite.config.gitvane-original.js"))
            .expect("original config"),
        config
    );
    assert!(fixture_file("preview_svelte_vite5", "src/App.svelte").contains("<Item"));
}

#[test]
fn svelte_preview_setup_preserves_manual_preview_without_supported_evidence() {
    let guest = tempfile::tempdir().expect("guest directory");
    fs::write(guest.path().join("vite.config.mjs"), CONFIG).expect("config");
    assert!(!prepare_svelte_preview(guest.path()).expect("unsupported project"));
    assert_eq!(fs::read_to_string(guest.path().join("vite.config.mjs")).expect("config"), CONFIG);
    fs::write(guest.path().join("package.json"), PACKAGE).expect("package");
    fs::write(guest.path().join("vite.config.ts"), CONFIG).expect("second config");
    assert!(!prepare_svelte_preview(guest.path()).expect("ambiguous config"));
    assert_eq!(fs::read_to_string(guest.path().join("vite.config.mjs")).expect("config"), CONFIG);
    assert!(!guest.path().join("gitvane-preview-adapter").exists());
    fs::remove_file(guest.path().join("vite.config.ts")).expect("remove extra config");
    fs::write(guest.path().join("package.json"), PACKAGE.replace("^5.0.0", "^3.0.0"))
        .expect("unsupported package");
    assert!(!prepare_svelte_preview(guest.path()).expect("unsupported version"));
    assert_eq!(fs::read_to_string(guest.path().join("vite.config.mjs")).expect("config"), CONFIG);
}
