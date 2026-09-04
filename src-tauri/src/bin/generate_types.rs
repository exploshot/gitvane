use specta_typescript::{BigIntExportBehavior, Typescript};

const BINDINGS_OUTPUT_PATH: &str = "src/types/generated/bindings.ts";

fn main() {
    let typescript_config = Typescript::default().bigint(BigIntExportBehavior::Number);
    let export_result = ngg::specta_builder().export(typescript_config, BINDINGS_OUTPUT_PATH);

    if let Err(err) = export_result {
        eprintln!("fatal: failed to export typescript bindings: {err}");
        std::process::exit(1);
    }
}
