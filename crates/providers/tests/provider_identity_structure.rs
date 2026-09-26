use std::fs;
use std::path::Path;

use syn::visit::Visit;

const MIN_PROVIDER_SOURCE_FILES: usize = 10;
const SHARED_IDENTITY_ENUMS: usize = 2;
const IDENTITY_PAIRS: [[&str; 2]; 2] = [["GitHub", "GitLab"], ["Cloud", "SelfHosted"]];

#[derive(Default)]
struct IdentitySyntax {
    enum_definitions: Vec<String>,
    converters: Vec<String>,
}

fn variant_names(item: &syn::ItemEnum, keep: impl Fn(&syn::Variant) -> bool) -> Vec<String> {
    item.variants
        .iter()
        .filter(|variant| keep(variant))
        .map(|variant| variant.ident.to_string())
        .collect()
}

fn contains_pair(variants: &[String], pair: &[&str; 2]) -> bool {
    pair.iter().all(|name| variants.iter().any(|variant| variant == name))
}

fn variant_name(path: &syn::Path) -> Option<&str> {
    path.segments.last().map(|segment| segment.ident.to_string()).and_then(|name| {
        match name.as_str() {
            "GitHub" => Some("GitHub"),
            "GitLab" => Some("GitLab"),
            "Cloud" => Some("Cloud"),
            "SelfHosted" => Some("SelfHosted"),
            _ => None,
        }
    })
}

impl<'ast> Visit<'ast> for IdentitySyntax {
    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        let all_variants = variant_names(item, |_| true);
        let unit_variants =
            variant_names(item, |variant| matches!(variant.fields, syn::Fields::Unit));
        if IDENTITY_PAIRS.iter().any(|pair| {
            contains_pair(&unit_variants, pair)
                || (all_variants.len() == pair.len() && contains_pair(&all_variants, pair))
        }) {
            self.enum_definitions.push(item.ident.to_string());
        }
        syn::visit::visit_item_enum(self, item);
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if matches!(item.sig.ident.to_string().as_str(), "wire_kind" | "domain_kind") {
            self.converters.push(item.sig.ident.to_string());
        }
        syn::visit::visit_item_fn(self, item);
    }

    fn visit_expr_match(&mut self, item: &'ast syn::ExprMatch) {
        let mapped_variants = item
            .arms
            .iter()
            .filter(|arm| {
                let syn::Pat::Path(source) = &arm.pat else { return false };
                let syn::Expr::Path(target) = &*arm.body else { return false };
                variant_name(&source.path) == variant_name(&target.path)
                    && variant_name(&source.path).is_some()
            })
            .count();
        if mapped_variants >= 2 && mapped_variants == item.arms.len() {
            self.converters.push("identity variant match".to_owned());
        }
        syn::visit::visit_expr_match(self, item);
    }
}

fn inspect_source(source: &str, syntax: &mut IdentitySyntax) {
    let file = syn::parse_file(source).expect("provider source parses");
    syntax.visit_file(&file);
}

fn inspect_directory(directory: &Path, syntax: &mut IdentitySyntax) -> usize {
    let mut files = 0;
    for entry in fs::read_dir(directory).expect("provider source directory exists") {
        let path = entry.expect("provider source entry is readable").path();
        if path.is_dir() {
            files += inspect_directory(&path, syntax);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = fs::read_to_string(&path).expect("provider source is readable");
            inspect_source(&source, syntax);
            files += 1;
        }
    }
    files
}

#[test]
fn provider_identity_has_one_shared_definition_and_no_mirror_converters() {
    let providers = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = providers.parent().expect("crates directory").parent().expect("workspace");
    let shared = fs::read_to_string(workspace.join("crates/shared-types/src/provider.rs"))
        .expect("shared provider source is readable");
    let mut shared_syntax = IdentitySyntax::default();
    inspect_source(&shared, &mut shared_syntax);
    assert_eq!(shared_syntax.enum_definitions.len(), SHARED_IDENTITY_ENUMS);

    let mut syntax = IdentitySyntax::default();
    let population = inspect_directory(&providers.join("src"), &mut syntax);
    assert!(population >= MIN_PROVIDER_SOURCE_FILES, "provider source population: {population}");
    let commands = fs::read_to_string(workspace.join("src-tauri/src/provider_commands.rs"))
        .expect("provider commands are readable");
    inspect_source(&commands, &mut syntax);
    assert!(
        syntax.enum_definitions.is_empty(),
        "mirrored provider enums: {:?}",
        syntax.enum_definitions
    );
    assert!(syntax.converters.is_empty(), "provider identity converters: {:?}", syntax.converters);
}

#[test]
fn provider_identity_detector_rejects_mirrors_and_converters() {
    let source = r#"
        enum ProviderKind { GitHub, GitLab }
        enum Deployment { Cloud, SelfHosted }
        enum ServerVersion { Cloud, SelfHosted { release: String }, Undisclosed }
        enum ProviderPayload { GitHub { id: u64 }, GitLab { id: u64 } }
        enum HostKind { GitHub, GitLab, Gitea }
        fn wire_kind(kind: ProviderKind) -> ProviderKind {
            match kind {
                ProviderKind::GitHub => ProviderKind::GitHub,
                ProviderKind::GitLab => ProviderKind::GitLab,
            }
        }
    "#;
    let mut syntax = IdentitySyntax::default();
    inspect_source(source, &mut syntax);
    assert_eq!(
        syntax.enum_definitions,
        ["ProviderKind", "Deployment", "ProviderPayload", "HostKind"]
    );
    assert_eq!(syntax.converters.len(), 2);
}
