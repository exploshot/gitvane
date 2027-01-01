use super::{render_table, sanitize};
use crate::copy;
use shared_types::{RemoteEntry, compare_names};

pub fn render(remotes: &[RemoteEntry]) -> String {
    if remotes.is_empty() {
        return format!("{}\n{}\n", copy::REMOTE_TITLE, copy::REMOTE_NONE);
    }
    let mut ordered: Vec<_> = remotes.iter().collect();
    ordered.sort_by(|left, right| compare_names(&left.name, &right.name));
    let rows = ordered
        .iter()
        .map(|remote| [sanitize(&remote.name), sanitize(&remote.sanitized_url)])
        .collect();
    let headers = [copy::REMOTE_HEADER_NAME.as_str(), copy::REMOTE_HEADER_URL.as_str()];
    render_table(&copy::REMOTE_TITLE, headers, rows)
}
