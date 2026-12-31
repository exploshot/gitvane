pub fn revision_browser_file_title(path: &str, line: Option<usize>) -> String {
    match line {
        Some(line) => format!("{path}:{line}"),
        None => path.to_owned(),
    }
}

pub fn revision_browser_hit(line: usize, text: &str) -> String {
    format!("{line}: {text}")
}
