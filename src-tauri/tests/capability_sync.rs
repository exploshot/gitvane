use std::{collections::BTreeSet, fs};

const CAPABILITIES_DIRECTORY: &str = "capabilities";
const MCP_CONFIG_PATH: &str = "tauri.mcp.conf.json";
const CAPABILITY_EXTENSION: &str = "json";
const SECURITY_CAPABILITIES_POINTER: &str = "/app/security/capabilities";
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
        let identifier = value
            .get(IDENTIFIER_FIELD)
            .and_then(|field| field.as_str())
            .unwrap_or_else(|| {
                panic!("{}: missing string field {IDENTIFIER_FIELD}", path.display())
            });
        identifiers.insert(identifier.to_owned());
    }
    assert!(
        file_count > 0,
        "discovered zero capability files under {CAPABILITIES_DIRECTORY}; this guard is \
         vacuous when the directory is empty or unreadable"
    );
    assert_eq!(
        identifiers.len(),
        file_count,
        "duplicate or missing {IDENTIFIER_FIELD} across capability files in \
         {CAPABILITIES_DIRECTORY}"
    );
    identifiers
}

fn mcp_capability_identifiers() -> BTreeSet<String> {
    let contents = fs::read_to_string(MCP_CONFIG_PATH)
        .unwrap_or_else(|error| panic!("read {MCP_CONFIG_PATH}: {error}"));
    let value: serde_json::Value = serde_json::from_str(&contents)
        .unwrap_or_else(|error| panic!("parse {MCP_CONFIG_PATH}: {error}"));
    let entries = value
        .pointer(SECURITY_CAPABILITIES_POINTER)
        .and_then(|field| field.as_array())
        .unwrap_or_else(|| {
            panic!("{MCP_CONFIG_PATH}: missing array at {SECURITY_CAPABILITIES_POINTER}")
        });
    assert!(
        !entries.is_empty(),
        "{MCP_CONFIG_PATH}: {SECURITY_CAPABILITIES_POINTER} is empty"
    );
    entries
        .iter()
        .filter_map(|entry| match entry {
            serde_json::Value::String(identifier) => Some(identifier.clone()),
            serde_json::Value::Object(_) => entry
                .get(IDENTIFIER_FIELD)
                .and_then(|field| field.as_str())
                .map(str::to_owned)
                .or_else(|| {
                    panic!(
                        "{MCP_CONFIG_PATH}: object entry missing {IDENTIFIER_FIELD}: {entry}"
                    )
                }),
            other => panic!(
                "{MCP_CONFIG_PATH}: capability entry is neither string nor object: {other}"
            ),
        })
        .collect()
}

#[test]
fn mcp_capability_list_is_a_superset_of_discovered_capability_files() {
    let discovered = discovered_capability_identifiers();
    let mcp = mcp_capability_identifiers();
    let missing: Vec<&String> = discovered.difference(&mcp).collect();
    // Intentional exclusion: name the identifier in an explicit allow-list
    // const here instead of deleting this assertion. See NGG-270.
    assert!(
        missing.is_empty(),
        "capability file(s) auto-discovered under {CAPABILITIES_DIRECTORY} are absent from \
         {MCP_CONFIG_PATH}'s app.security.capabilities list: {missing:?}"
    );
}
