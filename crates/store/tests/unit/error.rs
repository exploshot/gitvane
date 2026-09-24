use std::fs;
use std::path::Path;

use shared_errors::Error;
use syn::visit::Visit;
use syn::{ExprStruct, Item, PathArguments, ReturnType, Type, TypeParamBound};

use crate::error::{store_err, store_failure};

#[test]
fn store_err_preserves_operation_table_and_display_detail() {
    let table = String::from("mutable_table");
    let detail = "redb transaction failed while reading table metadata at offset 4096";
    let error = store_err("read", &table)(std::io::Error::other(detail));
    match error {
        Error::Store { operation, table, detail } => {
            assert_eq!(operation, "read");
            assert_eq!(table, "mutable_table");
            assert_eq!(
                detail,
                "redb transaction failed while reading table metadata at offset 4096"
            );
        }
        other => panic!("expected store error, got {other:?}"),
    }
}

#[test]
fn store_failure_preserves_operation_table_and_detail() {
    let error = store_failure("validate", "durable_table", "invalid record");
    match error {
        Error::Store { operation, table, detail } => {
            assert_eq!(operation, "validate");
            assert_eq!(table, "durable_table");
            assert_eq!(detail, "invalid record");
        }
        other => panic!("expected store error, got {other:?}"),
    }
}

struct StoreConstructor(bool);

impl<'ast> Visit<'ast> for StoreConstructor {
    fn visit_expr_struct(&mut self, node: &'ast ExprStruct) {
        let mut segments = node.path.segments.iter().rev();
        if segments.next().is_some_and(|segment| segment.ident == "Store")
            && segments.next().is_some_and(|segment| segment.ident == "Error")
        {
            self.0 = true;
        }
        syn::visit::visit_expr_struct(self, node);
    }
}

fn is_error_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(path) if path.path.segments.last().is_some_and(|segment| segment.ident == "Error"))
}

fn returns_error(output: &ReturnType) -> bool {
    match output {
        ReturnType::Type(_, ty) if is_error_type(ty) => true,
        ReturnType::Type(_, ty) => match ty.as_ref() {
            Type::ImplTrait(impl_trait) => impl_trait.bounds.iter().any(|bound| {
                let TypeParamBound::Trait(bound) = bound else { return false };
                let Some(segment) = bound.path.segments.last() else { return false };
                segment.ident == "FnOnce"
                    && matches!(&segment.arguments, PathArguments::Parenthesized(args)
                        if matches!(&args.output, ReturnType::Type(_, output) if is_error_type(output)))
            }),
            _ => false,
        },
        ReturnType::Default => false,
    }
}

#[test]
fn root_store_modules_have_no_private_store_error_constructors() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut scanned = 0;
    let mut offenders = Vec::new();
    for entry in fs::read_dir(&root).expect("read store source directory") {
        let path = entry.expect("read store source entry").path();
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let name = path.file_name().expect("source filename").to_string_lossy();
        if matches!(name.as_ref(), "error.rs" | "recovery.rs" | "schema.rs") {
            continue;
        }
        scanned += 1;
        let source = fs::read_to_string(&path).expect("read store source file");
        let parsed = syn::parse_file(&source).expect("parse store source file");
        for item in parsed.items {
            let Item::Fn(function) = item else { continue };
            if !returns_error(&function.sig.output) {
                continue;
            }
            let mut constructor = StoreConstructor(false);
            constructor.visit_block(&function.block);
            if constructor.0 {
                offenders.push(format!("{}::{}", path.display(), function.sig.ident));
            }
        }
    }
    assert!(scanned >= 17, "expected at least 17 modules, scanned {scanned}");
    assert!(offenders.is_empty(), "private Store constructors: {offenders:?}");
}
