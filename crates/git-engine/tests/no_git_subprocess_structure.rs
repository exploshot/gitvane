use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use syn::visit::Visit;

const MIN_SOURCE_FILES: usize = 1000;
const MIN_PROCESS_STARTS: usize = 20;
const TEST_CRATE: &str = "test-support";

#[derive(Default)]
struct ProcessStarts {
    git_names: BTreeSet<String>,
    programs: Vec<syn::Expr>,
}

fn names_git(value: &str) -> bool {
    Path::new(value).file_name().is_some_and(|name| name == "git" || name == "git-lfs")
}

fn last_segment(path: &syn::Path) -> Option<String> {
    path.segments.last().map(|segment| segment.ident.to_string())
}

impl ProcessStarts {
    fn starts_git(&self, program: &syn::Expr) -> bool {
        match program {
            syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(text), .. }) => {
                names_git(&text.value())
            }
            syn::Expr::Path(path) => {
                last_segment(&path.path).is_some_and(|name| self.git_names.contains(&name))
            }
            syn::Expr::Reference(reference) => self.starts_git(&reference.expr),
            _ => false,
        }
    }

    fn name(&mut self, ident: &syn::Ident, value: &syn::Expr) {
        if let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(text), .. }) = value
            && names_git(&text.value())
        {
            self.git_names.insert(ident.to_string());
        }
    }
}

impl<'ast> Visit<'ast> for ProcessStarts {
    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        self.name(&item.ident, &item.expr);
        syn::visit::visit_item_const(self, item);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = call.func.as_ref() {
            let names: Vec<_> =
                path.path.segments.iter().map(|part| part.ident.to_string()).collect();
            if let ([.., owner, name], Some(program)) = (names.as_slice(), call.args.first())
                && owner == "Command"
                && name == "new"
            {
                self.programs.push(program.clone());
            }
        }
        syn::visit::visit_expr_call(self, call);
    }
}

fn rust_sources(directory: &Path, inside_sources: bool, sources: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).expect("read directory") {
        let path = entry.expect("read entry").path();
        let name = path.file_name().expect("entry name").to_str().expect("UTF-8 name");
        if path.is_dir() {
            if name != TEST_CRATE && name != "tests" && name != "target" && name != "vendor" {
                rust_sources(&path, inside_sources || name == "src", sources);
            }
        } else if inside_sources && path.extension().is_some_and(|extension| extension == "rs") {
            sources.push(path);
        }
    }
}

fn process_starts(source: &str) -> ProcessStarts {
    let mut starts = ProcessStarts::default();
    starts.visit_file(&syn::parse_file(source).expect("parse Rust source"));
    starts
}

// see NGG-4248
#[test]
fn no_product_code_starts_the_git_program() {
    let caught = process_starts(
        "const TOOL: &str = \"/usr/bin/git\"; fn run() { Command::new(TOOL); \
         std::process::Command::new(\"git\"); Command::new(\"ssh\"); }",
    );
    assert_eq!(caught.programs.iter().filter(|program| caught.starts_git(program)).count(), 2);

    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates directory");
    let mut sources = Vec::new();
    rust_sources(crates, false, &mut sources);
    assert!(sources.len() >= MIN_SOURCE_FILES, "{}", sources.len());
    let mut population = 0;
    let mut offenders = Vec::new();
    for path in &sources {
        let starts = process_starts(&std::fs::read_to_string(path).expect("read Rust source"));
        population += starts.programs.len();
        if starts.programs.iter().any(|program| starts.starts_git(program)) {
            offenders.push(path.clone());
        }
    }
    assert!(population >= MIN_PROCESS_STARTS, "{population}");
    assert!(offenders.is_empty(), "{offenders:#?}");
}
