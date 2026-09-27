use std::fs;
use std::path::{Path, PathBuf};

const REMOVED_APIS: [&str; 5] =
    ["resolve_account_credential", "diff_versions", "from_verifier", "is_nested", "is_older_than"];
const RUST_EXTENSION: &str = "rs";
const MIN_SOURCE_FILES: usize = 40;
const MIN_FUNCTIONS: usize = 500;

fn source_files(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("provider source directory is readable") {
        let path = entry.expect("provider source entry is readable").path();
        if path.is_dir() {
            source_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == RUST_EXTENSION) {
            files.push(path);
        }
    }
}

fn collect_functions(items: &[syn::Item], names: &mut Vec<String>) {
    for item in items {
        match item {
            syn::Item::Fn(function) => names.push(function.sig.ident.to_string()),
            syn::Item::Impl(block) => {
                for member in &block.items {
                    if let syn::ImplItem::Fn(function) = member {
                        names.push(function.sig.ident.to_string());
                    }
                }
            }
            syn::Item::Trait(definition) => {
                for member in &definition.items {
                    if let syn::TraitItem::Fn(function) = member {
                        names.push(function.sig.ident.to_string());
                    }
                }
            }
            syn::Item::Mod(module) => {
                if let Some((_, nested)) = &module.content {
                    collect_functions(nested, names);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn unused_provider_operations_are_removed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    source_files(&root, &mut files);
    let mut names = Vec::new();
    for path in &files {
        let source = fs::read_to_string(path).expect("provider source is readable");
        let syntax = syn::parse_file(&source).expect("provider source parses");
        collect_functions(&syntax.items, &mut names);
    }
    assert!(files.len() >= MIN_SOURCE_FILES, "inspected {} source files", files.len());
    assert!(names.len() >= MIN_FUNCTIONS, "inspected {} functions", names.len());
    let offenders: Vec<_> =
        REMOVED_APIS.iter().filter(|removed| names.iter().any(|name| name == *removed)).collect();
    assert!(offenders.is_empty(), "unused APIs: {offenders:?}");
}
