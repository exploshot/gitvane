use super::sanitize;

const STAGED: &str = "Staged";
const UNSTAGED: &str = "Unstaged";

pub fn staged(paths: &[String]) -> String {
    render(STAGED, paths)
}

pub fn unstaged(paths: &[String]) -> String {
    render(UNSTAGED, paths)
}

fn render(verb: &str, paths: &[String]) -> String {
    let list = paths.iter().map(|path| sanitize(path)).collect::<Vec<_>>().join(", ");
    format!("{verb} {list}\n")
}
