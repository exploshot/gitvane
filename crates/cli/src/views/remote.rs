use super::{render_table, sanitize};
use crate::copy;
use shared_types::{RemoteEntry, compare_names};

pub fn render(remotes: &[RemoteEntry]) -> String {
    if remotes.is_empty() {
        return format!("{}\n{}\n", copy::COMMON_REMOTES, copy::REMOTE_NONE);
    }
    let mut ordered: Vec<_> = remotes.iter().collect();
    ordered.sort_by(|left, right| compare_names(&left.name, &right.name));
    let rows = ordered
        .iter()
        .map(|remote| [sanitize(&remote.name), sanitize(&remote.sanitized_url)])
        .collect();
    let headers = [copy::COMMON_NAME_HEADER.as_str(), copy::COMMON_URL.as_str()];
    render_table(&copy::COMMON_REMOTES, headers, rows)
}
