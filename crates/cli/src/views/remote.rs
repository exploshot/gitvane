use super::{render_table, sanitize};
use shared_types::RemoteEntry;

const TITLE: &str = "Remotes";
const HEADERS: [&str; 2] = ["NAME", "URL"];
const EMPTY: &str = "Remotes\nNo remotes.\n";

pub fn render(remotes: &[RemoteEntry]) -> String {
    if remotes.is_empty() {
        return EMPTY.to_owned();
    }
    let mut ordered: Vec<_> = remotes.iter().collect();
    ordered.sort_by(|left, right| left.name.cmp(&right.name));
    let rows = ordered
        .iter()
        .map(|remote| [sanitize(&remote.name), sanitize(&remote.sanitized_url)])
        .collect();
    render_table(TITLE, HEADERS, rows)
}
