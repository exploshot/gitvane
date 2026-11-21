use std::fs;
use std::path::{Path, PathBuf};

const BANNER_FUNCTION_MARKERS: [&str; 2] = ["banner", "callout"];
const BANNER_SELECTOR_SUFFIX: &str = "_BANNER_SELECTOR";

fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            rust_files(&path, into);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            into.push(path);
        }
    }
}

fn is_banner_renderer(line: &str) -> bool {
    let trimmed = line.trim_start();
    let declaration = trimmed
        .strip_prefix("pub(super) fn ")
        .or_else(|| trimmed.strip_prefix("pub(crate) fn "))
        .or_else(|| trimmed.strip_prefix("pub fn "))
        .or_else(|| trimmed.strip_prefix("fn "));
    declaration.is_some_and(|rest| {
        let name = rest.split('(').next().unwrap_or_default();
        BANNER_FUNCTION_MARKERS.iter().any(|marker| name.contains(marker))
    })
}

#[test]
fn no_inline_banner_renderers_remain() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(!files.is_empty());
    let mut scanned = 0;
    let mut offenders = Vec::new();
    for file in &files {
        let text = fs::read_to_string(file).expect("read source");
        scanned += 1;
        for line in text.lines() {
            let banner_fn = is_banner_renderer(line);
            let banner_selector = line.contains(BANNER_SELECTOR_SUFFIX);
            if banner_fn || banner_selector {
                offenders.push(line.trim().to_owned());
            }
        }
    }
    assert!(scanned > 0);
    assert!(scanned >= files.len());
    assert!(offenders.is_empty(), "{offenders:?}");
}
