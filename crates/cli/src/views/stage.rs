use super::sanitize;
use crate::copy;

pub fn staged(paths: &[String]) -> String {
    listed(paths, copy::stage_staged)
}

pub fn unstaged(paths: &[String]) -> String {
    listed(paths, copy::stage_unstaged)
}

pub fn intent_to_add(paths: &[String]) -> String {
    listed(paths, copy::stage_intent)
}

pub fn restored(paths: &[String]) -> String {
    listed(paths, copy::stage_restored)
}

fn listed(paths: &[String], line: fn(String) -> String) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let list = paths.iter().map(|path| sanitize(path)).collect::<Vec<_>>().join(", ");
    format!("{}\n", line(list))
}
