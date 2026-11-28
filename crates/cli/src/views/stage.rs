use super::sanitize;

const STAGED: &str = "Staged";
const UNSTAGED: &str = "Unstaged";
const RESTORED: &str = "Restored";

pub fn staged(paths: &[String]) -> String {
    render(STAGED, paths)
}

pub fn unstaged(paths: &[String]) -> String {
    render(UNSTAGED, paths)
}

pub fn restored(paths: &[String]) -> String {
    render(RESTORED, paths)
}

fn render(verb: &str, paths: &[String]) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let list = paths.iter().map(|path| sanitize(path)).collect::<Vec<_>>().join(", ");
    format!("{verb} {list}\n")
}
