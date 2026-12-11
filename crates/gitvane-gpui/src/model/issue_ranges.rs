use std::ops::Range;

use gitvane_core::issue_references::{ReferenceBinding, parse_issue_references};

pub fn issue_ranges<'a>(
    text: &'a str,
    binding: ReferenceBinding<'a>,
) -> impl Iterator<Item = Range<usize>> + 'a {
    parse_issue_references(text)
        .into_iter()
        .filter(move |reference| reference.is_bound(&binding))
        .map(|reference| reference.range)
}

pub fn issue_key_texts<'a>(
    text: &'a str,
    binding: ReferenceBinding<'a>,
) -> impl Iterator<Item = &'a str> + 'a {
    issue_ranges(text, binding).filter_map(|range| text.get(range))
}
