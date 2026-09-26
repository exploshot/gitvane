use std::fs;
use std::path::{Path, PathBuf};
use syn::visit::Visit;
use syn::{punctuated::Punctuated, Attribute, Meta, Token};

const MIN_DAEMON_SOURCE_FILES: usize = 10;

#[derive(Default)]
struct TestAttributeVisitor {
    found: bool,
}

impl<'ast> Visit<'ast> for TestAttributeVisitor {
    fn visit_attribute(&mut self, attribute: &'ast Attribute) {
        let path = attribute.path();
        if path.segments.last().is_some_and(|segment| segment.ident == "test")
            || ((path.is_ident("cfg") || path.is_ident("cfg_attr"))
                && contains_test_gate(&attribute.meta))
        {
            self.found = true;
        }
    }
}

fn contains_test_gate(meta: &Meta) -> bool {
    match meta {
        Meta::Path(path) => path.is_ident("test"),
        Meta::List(list) => list
            .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            .unwrap()
            .iter()
            .any(contains_test_gate),
        Meta::NameValue(_) => false,
    }
}

fn contains_test_code(source: &str) -> bool {
    let file = syn::parse_file(source).unwrap();
    let mut visitor = TestAttributeVisitor::default();
    visitor.visit_file(&file);
    visitor.found
}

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
            contains_test_code(&contents)
        })
        .collect::<Vec<_>>();
    assert!(offenders.is_empty(), "test code in daemon sources: {offenders:?}");
}

#[test]
fn parsed_attributes_detect_test_code_regardless_of_spacing_or_nesting() {
    for source in [
        "#[cfg(test)] mod tests {}",
        "#[cfg (test)] mod tests {}",
        "#[cfg(any(test, feature = \"x\"))] mod tests {}",
        "#[cfg_attr(test, allow(dead_code))] mod tests {}",
        "#[test] fn check() {}",
        "#[tokio::test] async fn check() {}",
    ] {
        assert!(contains_test_code(source), "missed test attribute: {source}");
    }
    assert!(!contains_test_code(
        "const TEXT: &str = \"#[cfg(test)]\";\n#[cfg(feature = \"x\")] fn run() {}"
    ));
}
