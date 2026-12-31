use super::sanitize;
use crate::copy;
use shared_types::TagCreateOutcome;

pub fn render(outcome: &TagCreateOutcome) -> String {
    let name = sanitize(&outcome.tag_name);
    let target = sanitize(&outcome.target_oid);
    let line = match outcome.annotated {
        true => copy::tag_annotated(name, target),
        false => copy::tag_created(name, target),
    };
    format!("{line}\n")
}

pub fn list(names: &[String]) -> String {
    names.iter().map(|name| format!("{}\n", sanitize(name))).collect()
}

pub fn deleted(name: &str) -> String {
    format!("{}\n", copy::tag_deleted(sanitize(name)))
}
