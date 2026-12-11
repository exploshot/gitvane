use proc_macro2::{TokenStream, TokenTree};
use std::fs;
use std::path::{Path, PathBuf};
use syn::visit::Visit;
use syn::{Attribute, Meta};

const MIN_DAEMON_SOURCE_FILES: usize = 10;
const MIN_DAEMON_DATA_DIRECTORY_CALL_SITES: usize = 3;

#[derive(Default)]
struct TestAttributeVisitor {
    found: bool,
}

impl<'ast> Visit<'ast> for TestAttributeVisitor {
    fn visit_attribute(&mut self, attribute: &'ast Attribute) {
        let path = attribute.path();
        if path.segments.last().is_some_and(|segment| segment.ident == "test")
            || matches!(&attribute.meta, Meta::List(list) if contains_test_ident(list.tokens.clone()))
        {
            self.found = true;
        }
    }
}

fn contains_test_ident(tokens: TokenStream) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Ident(ident) => ident == "test",
        TokenTree::Group(group) => contains_test_ident(group.stream()),
        _ => false,
    })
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

#[test]
fn cfg_attr_detects_nested_test_macro_on_source_function() {
    assert!(contains_test_code("#[cfg_attr(feature = \"x\", tokio::test)] async fn check() {}"));
}

#[test]
fn cfg_attr_allows_valid_non_meta_nested_arguments() {
    assert!(!contains_test_code(
        "#[cfg_attr(target_arch = \"x86_64\", repr(align(16)))] struct Aligned;"
    ));
}

#[test]
fn daemon_progress_placeholder_comment_is_ticket_only() {
    let source = include_str!("../src/main.rs");
    assert!(source.contains("// see NGG-241"));
    assert!(
        !source.contains(
            "// Remote push progress is NGG-241 step 5; sessions poll CommitIndexProgress."
        )
    );
}

#[test]
fn daemon_run_host_and_worker_bundle_use_packaged_resources() {
    let source = include_str!("../src/main.rs");
    let lookup = function_body(source, "fn packaged_resource_directory(owned: bool)");
    assert!(!lookup.trim().is_empty());
    assert!(lookup.contains("gitvane_core::agent_run_setup::owned_daemon_resource_directory()"));
    assert!(lookup.contains("gitvane_core::agent_run_setup::discover_daemon_resource_directory"));
    let worker = function_body(source, "fn worker_bundle(");
    assert!(!worker.trim().is_empty());
    assert!(worker.contains("packaged_resource_directory(owned)?"));
    let host = function_body(source, "async fn initialize_agent_runs(");
    assert!(!host.trim().is_empty());
    assert!(host.contains("packaged_resource_directory(owned),"));
    assert!(!host.contains("packaged_resource_directory(owned)?"));
    assert!(host.contains("open_cli_bus_sql_store"));
}

#[test]
fn daemon_run_host_worker_bundle_and_preview_share_data_directory() -> Result<(), &'static str> {
    let source = include_str!("../src/main.rs");
    let definitions = source.matches("fn daemon_data_directory(").count();
    assert_eq!(definitions, 1);
    let call_sites = source.matches("daemon_data_directory(").count() - definitions;
    assert!(call_sites >= MIN_DAEMON_DATA_DIRECTORY_CALL_SITES);
    let helper = function_body(source, "fn daemon_data_directory(");
    assert!(helper.contains("workspace_runtime::app_data::run_data_directory(owned, ||"));
    assert!(helper.contains("runtime_data_directory(config_directory)"));
    let worker = function_body(source, "fn worker_bundle(");
    assert!(worker.contains("daemon_data_directory(config_directory, owned)?"));
    assert!(!worker.contains("runtime_data_directory(config_directory)"));
    let host = function_body(source, "async fn initialize_agent_runs(");
    assert!(host.contains("daemon_data_directory(config_directory, owned)?"));
    assert!(!host.contains("runtime_data_directory(config_directory)"));
    let preview = function_body(source, "async fn serve_claimed(")
        .split_once(".with_preview_mapping_opener(move || {")
        .ok_or("preview mapping opener")?
        .1
        .split_once(".with_agent_run_host(")
        .ok_or("preview mapping opener boundary")?
        .0;
    assert!(preview.contains("daemon_data_directory(&store_config_directory, owned)?"));
    assert!(!preview.contains("runtime_data_directory("));
    let startup = function_body(source, "fn serve(");
    assert!(startup.contains("worker_backend(&runtime.config.path, owned)"));
    let backend = function_body(source, "fn worker_backend(");
    assert!(backend.contains("LazyWorkerBackend::new(config_directory.to_owned(), owned)"));
    let lazy_backend = include_str!("../src/worker_backend.rs");
    assert!(lazy_backend.contains("super::worker_bundle(&self.config_directory, self.owned)?"));
    Ok(())
}

#[test]
fn daemon_drains_sessions_before_stopping_history_index() {
    let source = include_str!("../src/main.rs");
    let shutdown = source
        .split("async fn serve_claimed(")
        .nth(1)
        .and_then(|source| source.split("let outcome = serve_listener").nth(1))
        .and_then(|source| source.split("let cache_drained").next());
    assert!(shutdown.is_some(), "daemon shutdown sequence is missing");
    let shutdown = shutdown.unwrap();
    let drained = shutdown.find("binding.shutdown_and_drain()");
    let index_joined = shutdown.find("join_history_index(&history_index)");
    assert!(drained.is_some(), "session drain is missing");
    assert!(index_joined.is_some(), "history index shutdown is missing");
    assert!(drained.unwrap() < index_joined.unwrap());
}

const NEXT_FUNCTION_MARKERS: [&str; 4] = ["\nfn ", "\npub fn ", "\nasync fn ", "\npub async fn "];

fn function_body<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = source.find(signature).expect("function signature");
    let rest = &source[start + signature.len()..];
    let end = NEXT_FUNCTION_MARKERS
        .iter()
        .filter_map(|marker| rest.find(marker))
        .min()
        .unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn daemon_guest_uses_configured_provider_gateway() {
    let daemon = function_body(include_str!("../src/main.rs"), "async fn initialize_agent_runs(");
    assert!(!daemon.trim().is_empty());
    assert!(daemon.contains("agent_run_setup::initialize_run_services("));
    assert!(!daemon.contains("NoEgressGateway"));
    let shared = function_body(
        include_str!("../../gitvane-core/src/agent_run_setup.rs"),
        "pub fn initialize_run_services(",
    );
    assert!(!shared.trim().is_empty());
    assert!(shared.contains("ProviderSessionGateway::configured(Arc::clone(&store))"));
    assert!(!shared.contains("NoEgressGateway"));
}

#[test]
fn function_body_stops_before_the_next_public_async_function() {
    let shared = function_body(
        include_str!("../../gitvane-core/src/agent_run_setup.rs"),
        "pub fn initialize_run_services(",
    );
    assert!(shared.contains("ProviderSessionGateway::configured"));
    assert!(!shared.contains("fn submit_agent_run"));
    assert!(!shared.contains("pub async fn "));
    let synthetic = function_body("fn first() {\n}\npub async fn second() {\n}", "fn first()");
    assert_eq!(synthetic, " {\n}");
}
