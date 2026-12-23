use std::ops::Range;

use gitvane_core::issue_references::{ReferenceBinding, parse_issue_references};
use gpui::SharedString;

use super::{Emphasis, PullRequestRowView};

const PULL_REQUEST_ISSUE_KEY_LIMIT: usize = 5;

pub fn issue_ranges<'a>(
    text: &'a str,
    binding: ReferenceBinding<'a>,
) -> impl Iterator<Item = Range<usize>> + 'a {
    parse_issue_references(text)
        .into_iter()
        .filter(move |reference| reference.is_bound(&binding))
        .map(|reference| reference.range)
}

fn issue_key_texts<'a>(
    text: &'a str,
    binding: ReferenceBinding<'a>,
) -> impl Iterator<Item = &'a str> + 'a {
    issue_ranges(text, binding).filter_map(|range| text.get(range))
}

pub fn comment_issue_ranges(
    text: &str,
    emphasis: &Emphasis,
    binding: ReferenceBinding,
) -> Vec<Range<usize>> {
    emphasis
        .comment_references(text)
        .iter()
        .filter(|reference| reference.is_bound(&binding))
        .map(|reference| reference.range.clone())
        .collect()
}

pub(super) fn referenced_issue_keys<'a>(
    repository_path: &'a str,
    texts: impl IntoIterator<Item = &'a str>,
) -> Vec<SharedString> {
    let binding = ReferenceBinding { prefixes: &[], provider_path: Some(repository_path) };
    let mut keys: Vec<SharedString> = Vec::new();
    for key in texts.into_iter().flat_map(|text| issue_key_texts(text, binding)) {
        if !keys.iter().any(|known| known.as_str() == key) {
            keys.push(SharedString::from(key.to_owned()));
        }
    }
    keys
}

pub(super) fn merged_issue_keys(
    mut stored: Vec<SharedString>,
    referenced: &[SharedString],
) -> Vec<SharedString> {
    for key in referenced {
        if !stored.contains(key) {
            stored.push(key.clone());
        }
    }
    stored.truncate(PULL_REQUEST_ISSUE_KEY_LIMIT);
    stored
}

#[derive(Default)]
pub struct LinkedIssueKeys {
    row: String,
    keys: Vec<SharedString>,
}

impl LinkedIssueKeys {
    pub fn of(row: &PullRequestRowView) -> Self {
        let texts = std::iter::once(row.title.as_str()).chain(row.detail.description.as_deref());
        let referenced = referenced_issue_keys(&row.repository, texts);
        Self { row: row.key.clone(), keys: merged_issue_keys(Vec::new(), &referenced) }
    }

    pub fn add_stored(&mut self, row: &str, stored: Vec<String>) {
        if self.row == row {
            let stored = stored.into_iter().map(SharedString::from).collect();
            self.keys = merged_issue_keys(stored, &self.keys);
        }
    }

    pub fn keys_of(&self, row: &PullRequestRowView) -> &[SharedString] {
        if self.row == row.key { self.keys.as_slice() } else { &[] }
    }
}
