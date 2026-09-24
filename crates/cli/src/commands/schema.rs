use crate::reply::{exit_code, Failure, Output, EXIT_SUCCESS, SCHEMA_VERSION};
use serde::Serialize;
use shared_errors::{ErrorClass, ERROR_CODES};

const COMMAND: &str = "schema";
const SUCCESS_CLASS: &str = "success";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Schema {
    schema_version: u32,
    exit_codes: Vec<ExitCodeEntry>,
    error_codes: &'static [&'static str],
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExitCodeEntry {
    class: &'static str,
    code: u8,
}

pub fn run() -> Result<Output, Failure> {
    let mut exit_codes = vec![ExitCodeEntry { class: SUCCESS_CLASS, code: EXIT_SUCCESS }];
    exit_codes.extend(
        ErrorClass::ALL
            .iter()
            .map(|class| ExitCodeEntry { class: class.as_str(), code: exit_code(*class) }),
    );
    let schema = Schema { schema_version: SCHEMA_VERSION, exit_codes, error_codes: ERROR_CODES };
    let text = render(&schema);
    Output::new(COMMAND, &schema, text)
}

fn render(schema: &Schema) -> String {
    let mut output = format!("schemaVersion {}\n", schema.schema_version);
    for entry in &schema.exit_codes {
        output.push_str(&format!("exit {} {}\n", entry.code, entry.class));
    }
    output
}
