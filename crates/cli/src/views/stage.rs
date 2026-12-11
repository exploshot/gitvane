use super::sanitize;

const STAGED: &str = "Staged";
const UNSTAGED: &str = "Unstaged";
const INTENT_TO_ADD: &str = "Marked intent-to-add";

pub fn staged(paths: &[String]) -> String {
    render(STAGED, paths)
}

pub fn unstaged(paths: &[String]) -> String {
    render(UNSTAGED, paths)
}

pub fn intent_to_add(paths: &[String]) -> String {
    render(INTENT_TO_ADD, paths)
}

pub fn render(verb: &str, paths: &[String]) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let list = paths.iter().map(|path| sanitize(path)).collect::<Vec<_>>().join(", ");
    format!("{verb} {list}\n")
}
