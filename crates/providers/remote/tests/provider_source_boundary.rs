use std::fs;
use std::path::Path;

const REMOTE_SOURCE: &str = "src";
const PROVIDER_SOURCE: &str = "../src/issue_tracker/assets.rs";
const TARGETS: [&str; 3] = ["ssh_staging.rs", "client.rs", PROVIDER_SOURCE];

#[test]
fn provider_runtime_sources_contain_no_test_modules_or_hooks() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let offenders: Vec<_> = TARGETS
        .iter()
        .map(|target| {
            if *target == PROVIDER_SOURCE {
                manifest.join(target)
            } else {
                manifest.join(REMOTE_SOURCE).join(target)
            }
        })
        .flat_map(|path| {
            let source = fs::read_to_string(&path).expect("provider source exists");
            source
                .lines()
                .enumerate()
                .filter(|(_, line)| {
                    let line = line.trim_start();
                    (line.starts_with("#[cfg(") && line.contains("test"))
                        || (line.starts_with("#[path =") && line.contains("/tests/"))
                        || line.contains("BootstrapPrefix")
                })
                .map(|(line, _)| format!("{}:{}", path.display(), line + 1))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(offenders.is_empty(), "test code in production source: {offenders:?}");
}
