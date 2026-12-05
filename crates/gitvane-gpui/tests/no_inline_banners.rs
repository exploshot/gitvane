use std::fs;
use std::path::{Path, PathBuf};

const BANNER_MARKERS: [&str; 2] = ["banner", "callout"];
const BANNER_SELECTOR_SUFFIX: &str = "_BANNER_SELECTOR";
const BANNER_FIXTURE: &str = "pub fn restack_banner(sections: &StackSections) -> Option<Div> {";
const SELECTOR_FIXTURE: &str = "pub const OPERATION_BANNER_SELECTOR: &str = \"operation-banner\";";
const HOST_FILE: &str = "views/repository/host.rs";
const PANEL_SUFFIX: &str = "_panel";
const RECEIVER: &str = "self.";
const PANEL_FIXTURE: &str = ".children(self.workers_panel(cx))";
const NON_PANEL_FIXTURE: &str = ".child(split_gutter(handle))";
const NON_BANNER_FIXTURE: &str = "pub fn dependency_row(row: &DependencyRowView) -> Div {";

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

fn declared_function(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let rest = ["pub(super) fn ", "pub(crate) fn ", "pub fn ", "fn "]
        .iter()
        .find_map(|prefix| trimmed.strip_prefix(prefix))?;
    rest.split(['(', '<']).next()
}

fn is_banner_renderer(line: &str) -> bool {
    declared_function(line).is_some_and(|name| {
        let lowered = name.to_lowercase();
        BANNER_MARKERS.iter().any(|marker| lowered.contains(marker))
    })
}

fn is_banner_selector(line: &str) -> bool {
    line.contains(BANNER_SELECTOR_SUFFIX)
}

fn is_inline_panel_call(line: &str) -> bool {
    line.split(RECEIVER)
        .skip(1)
        .any(|rest| rest.split_once('(').is_some_and(|(name, _)| name.ends_with(PANEL_SUFFIX)))
}

#[test]
fn the_banner_matcher_is_live() {
    assert!(is_inline_panel_call(PANEL_FIXTURE));
    assert!(!is_inline_panel_call(NON_PANEL_FIXTURE));
    assert!(is_banner_renderer(BANNER_FIXTURE));
    assert!(is_banner_selector(SELECTOR_FIXTURE));
    assert!(!is_banner_renderer(NON_BANNER_FIXTURE));
    assert!(!is_banner_selector(NON_BANNER_FIXTURE));
}

#[test]
fn no_inline_banner_renderers_remain() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(!files.is_empty());
    let mut functions = 0;
    let mut host_lines = 0;
    let mut offenders = Vec::new();
    for file in &files {
        let text = fs::read_to_string(file).expect("read source");
        let is_host = file.ends_with(HOST_FILE);
        for line in text.lines() {
            if is_host {
                host_lines += 1;
                if is_inline_panel_call(line) {
                    offenders.push(format!("{}: {}", file.display(), line.trim()));
                }
            }
            if declared_function(line).is_some() {
                functions += 1;
            }
            if is_banner_renderer(line) || is_banner_selector(line) {
                offenders.push(format!("{}: {}", file.display(), line.trim()));
            }
        }
    }
    assert!(functions > 0);
    assert!(host_lines > 0);
    assert!(offenders.is_empty(), "{offenders:?}");
}
