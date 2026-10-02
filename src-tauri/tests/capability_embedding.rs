use std::{collections::BTreeSet, fs};

const CAPABILITIES_DIRECTORY: &str = "capabilities";
const CAPABILITY_EXTENSION: &str = "json";
const IDENTIFIER_FIELD: &str = "identifier";

fn discovered_capability_identifiers() -> BTreeSet<String> {
    let entries = fs::read_dir(CAPABILITIES_DIRECTORY)
        .unwrap_or_else(|error| panic!("read {CAPABILITIES_DIRECTORY}: {error}"));
    let mut identifiers = BTreeSet::new();
    let mut file_count = 0usize;
    for entry in entries {
        let path = entry.unwrap_or_else(|error| panic!("read dir entry: {error}")).path();
        if path.extension().and_then(|extension| extension.to_str()) != Some(CAPABILITY_EXTENSION) {
            continue;
        }
        file_count += 1;
        let contents = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let value: serde_json::Value = serde_json::from_str(&contents)
            .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
        let identifier =
            value.get(IDENTIFIER_FIELD).and_then(|field| field.as_str()).unwrap_or_else(|| {
                panic!("{}: missing string field {IDENTIFIER_FIELD}", path.display())
            });
        identifiers.insert(identifier.to_owned());
    }
    assert!(
        file_count > 0,
        "discovered zero capability files under {CAPABILITIES_DIRECTORY}; this guard is \
         vacuous when the directory is empty or unreadable"
    );
    identifiers
}

fn embedded_capability_identifiers() -> BTreeSet<String> {
    let path = env!("NGG_EMBEDDED_CAPABILITIES_JSON");
    let contents = fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("read embedded capabilities {path}: {error}"));
    let value: serde_json::Value = serde_json::from_str(&contents)
        .unwrap_or_else(|error| panic!("parse embedded capabilities {path}: {error}"));
    let entries = value
        .as_object()
        .unwrap_or_else(|| panic!("embedded capabilities {path}: expected a JSON object"));
    assert!(!entries.is_empty(), "embedded capabilities {path}: object is empty");
    entries.keys().cloned().collect()
}

#[test]
fn embedded_capabilities_json_matches_every_discovered_capability_file() {
    let discovered = discovered_capability_identifiers();
    let embedded = embedded_capability_identifiers();
    let missing: Vec<&String> = discovered.difference(&embedded).collect();
    assert!(
        missing.is_empty(),
        "this test binary's OWN build.rs run embedded capabilities.json without \
         {missing:?}, present under {CAPABILITIES_DIRECTORY}; NGG_EMBEDDED_CAPABILITIES_JSON \
         points at {}: NGG-270",
        env!("NGG_EMBEDDED_CAPABILITIES_JSON")
    );
}
