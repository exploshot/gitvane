use std::fs;
use std::path::{Path, PathBuf};
use syn::visit::Visit;
use syn::{Expr, Lit, Meta, Token, punctuated::Punctuated};

const SOURCE_ROOTS: [&str; 2] = ["src", "../src"];
const MINIMUM_SOURCE_FILES: usize = 82;

#[derive(Default)]
struct TestHooks {
    offenders: Vec<String>,
}

fn contains_test(meta: &Meta) -> bool {
    match meta {
        Meta::Path(path) => path.segments.last().is_some_and(|segment| segment.ident == "test"),
        Meta::List(list) => list
            .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            .expect("conditional attribute parses")
            .iter()
            .any(contains_test),
        Meta::NameValue(_) => false,
    }
}

impl<'ast> Visit<'ast> for TestHooks {
    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        let path = attribute.path();
        let content = format!("{:?}", attribute.meta);
        let linked_test = match &attribute.meta {
            Meta::NameValue(value) if path.is_ident("path") => {
                matches!(&value.value, Expr::Lit(literal) if matches!(&literal.lit, Lit::Str(path) if path.value().contains("/tests/")))
            }
            _ => false,
        };
        if linked_test
            || ((path.is_ident("cfg") || path.is_ident("cfg_attr"))
                && contains_test(&attribute.meta))
            || (path.segments.last().is_some_and(|segment| segment.ident == "test")
                && !path.is_ident("cfg"))
        {
            self.offenders.push(content);
        }
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if item.ident == "tests" {
            self.offenders.push("test module".to_owned());
        }
        syn::visit::visit_item_mod(self, item);
    }

    fn visit_variant(&mut self, variant: &'ast syn::Variant) {
        if variant.ident == "BootstrapPrefix" {
            self.offenders.push("test-only bootstrap input".to_owned());
        }
        syn::visit::visit_variant(self, variant);
    }
}

fn rust_sources(root: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(root).expect("provider source directory exists") {
        let path = entry.expect("provider source entry is readable").path();
        if path.is_dir() {
            rust_sources(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

#[test]
fn provider_runtime_sources_contain_no_test_modules_or_hooks() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for root in SOURCE_ROOTS {
        rust_sources(&manifest.join(root), &mut files);
    }
    assert!(files.len() >= MINIMUM_SOURCE_FILES, "provider source inventory is incomplete");
    let mut offenders = Vec::new();
    for path in files {
        let source = fs::read_to_string(&path).expect("provider source exists");
        let syntax = syn::parse_file(&source).expect("provider source parses");
        let mut hooks = TestHooks::default();
        hooks.visit_file(&syntax);
        for hook in hooks.offenders {
            offenders.push(format!("{}: {hook}", path.display()));
        }
    }
    assert!(offenders.is_empty(), "test code in production source: {offenders:?}");
}

#[test]
fn source_boundary_recognizes_linked_modules_and_conditional_test_attributes() {
    let source = r#"
        #[cfg(test)]
        mod private;
        #[cfg(all(unix, test))]
        fn conditional() {}
        #[cfg_attr(feature = "fixture", tokio::test)]
        fn macro_test() {}
        #[path = "../tests/private.rs"]
        mod linked;
        mod tests;
    "#;
    let syntax = syn::parse_file(source).expect("fixture source parses");
    let mut hooks = TestHooks::default();
    hooks.visit_file(&syntax);
    assert_eq!(hooks.offenders.len(), 5);
}

#[test]
fn request_chunk_assembly_retains_one_merged_permit() {
    let source = include_str!("../src/server.rs");
    let syntax = syn::parse_file(source).expect("remote server source parses");
    let chunks = syntax
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Struct(item) if item.ident == "RequestChunks" => Some(item),
            _ => None,
        })
        .expect("request chunk state exists");
    let field = chunks
        .fields
        .iter()
        .find(|field| field.ident.as_ref().is_some_and(|ident| ident == "permit"))
        .expect("one chunk permit is retained");
    let syn::Type::Path(option) = &field.ty else { panic!("chunk permit must be optional") };
    let segment = option.path.segments.last().expect("permit type has a path segment");
    assert_eq!(segment.ident, "Option");
    let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        panic!("optional permit has a type argument")
    };
    let Some(syn::GenericArgument::Type(syn::Type::Path(permit))) = arguments.args.first() else {
        panic!("optional permit has a concrete type")
    };
    assert_eq!(
        permit.path.segments.last().expect("permit has a path segment").ident,
        "OwnedSemaphorePermit"
    );
    assert!(!source.contains("Vec<OwnedSemaphorePermit>"));
    assert!(source.contains("held.merge(permit)"));
    assert!(source.contains("bytes.merge(permit)"));
}

#[test]
fn bootstrap_fixture_controls_are_absent_under_every_feature() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cargo = fs::read_to_string(manifest.join("Cargo.toml")).unwrap();
    assert!(!cargo.contains("bootstrap-write-test-support"));
    for name in ["ssh_staging.rs", "ssh_bootstrap.rs", "lib.rs"] {
        let source = fs::read_to_string(manifest.join("src").join(name)).unwrap();
        assert!(!source.contains("BootstrapWriteGate"), "{name}");
        assert!(!source.contains("BootstrapWithGate"), "{name}");
        assert!(!source.contains("prepare_and_launch_with_write_gate"), "{name}");
        assert!(!source.contains("bootstrap_pipe_capacity_bytes"), "{name}");
        assert!(!source.contains("F_SETPIPE_SZ"), "{name}");
    }
}
