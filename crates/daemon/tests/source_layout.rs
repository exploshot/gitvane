use std::fs;
use std::path::{Path, PathBuf};

const MIN_DAEMON_SOURCE_FILES: usize = 10;

fn rust_sources(directory: &Path, sources: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, sources);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            sources.push(path);
        }
    }
}

#[test]
fn daemon_crates_have_no_test_code_in_source() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut sources = Vec::new();
    rust_sources(&workspace.join("daemon/src"), &mut sources);
    rust_sources(&workspace.join("daemon-binding/src"), &mut sources);
    assert!(sources.len() >= MIN_DAEMON_SOURCE_FILES, "daemon source inventory is incomplete");
    let offenders = sources
        .iter()
        .filter(|path| {
            let contents = fs::read_to_string(path).unwrap();
            contents.contains("#[cfg(test)]")
                || contents.contains("#[test]")
                || contents.contains("#[tokio::test")
        })
        .collect::<Vec<_>>();
    assert!(offenders.is_empty(), "test code in daemon sources: {offenders:?}");
}
