use super::sanitize;
use shared_types::TagCreateOutcome;

const LIGHTWEIGHT: &str = "Created tag";
const ANNOTATED: &str = "Created annotated tag";

pub fn render(outcome: &TagCreateOutcome) -> String {
    let prefix = match outcome.annotated {
        true => ANNOTATED,
        false => LIGHTWEIGHT,
    };
    format!("{prefix} {} at {}\n", sanitize(&outcome.tag_name), sanitize(&outcome.target_oid))
}
