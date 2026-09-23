use std::fs;
use std::path::Path;

#[test]
fn manifest_has_dependencies_and_none_are_tauri() {
    let manifest_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let manifest = fs::read_to_string(&manifest_path).expect("read core manifest");
    let parsed: toml::Value = toml::from_str(&manifest).expect("parse core manifest");
    let root = parsed.as_table().expect("manifest table");
    let production_dependencies = root
        .get("dependencies")
        .expect("production dependencies")
        .as_table()
        .expect("production dependency table");
    assert!(!production_dependencies.is_empty(), "production dependencies must be populated");
    let dependency_sections = ["dependencies", "dev-dependencies", "build-dependencies"];
    let mut dependencies = Vec::new();
    for section in dependency_sections {
        if let Some(value) = root.get(section) {
            dependencies.extend(value.as_table().expect("dependency table").keys());
        }
    }
    if let Some(targets) = root.get("target") {
        for target in targets.as_table().expect("target table").values() {
            let target = target.as_table().expect("target configuration table");
            for section in dependency_sections {
                if let Some(value) = target.get(section) {
                    dependencies.extend(value.as_table().expect("target dependency table").keys());
                }
            }
        }
    }
    assert!(!dependencies.is_empty(), "manifest dependency tables must be populated");
    assert!(
        dependencies.iter().all(|name| !name.to_ascii_lowercase().contains("tauri")),
        "gitvane-core must have no Tauri dependency"
    );
}
