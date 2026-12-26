use std::collections::BTreeMap;

const C_ESCAPES: [(u8, char); 7] =
    [(7, 'a'), (8, 'b'), (9, 't'), (10, 'n'), (11, 'v'), (12, 'f'), (13, 'r')];

pub fn push_quoted(text: &mut String, path: &str, quote_space: bool) {
    let start = text.len();
    for byte in path.bytes() {
        if let Some((_, escape)) = C_ESCAPES.iter().find(|(raw, _)| *raw == byte) {
            text.extend(['\\', *escape]);
        } else {
            match byte {
                b'"' | b'\\' => text.extend(['\\', char::from(byte)]),
                b' '..=b'~' => text.push(char::from(byte)),
                _ => text.push_str(&format!("\\{byte:03o}")),
            }
        }
    }
    if (quote_space && path.contains(' ')) || text[start..] != *path {
        text.insert(start, '"');
        text.push('"');
    }
}

pub const NAME_NOT_UTF8: &str = "(name not UTF-8)";
pub const TAGS_TRUNCATED: &str = "Showing the first 100,000 tags.";

pub fn marked(name: &str) -> String {
    format!("{name} {NAME_NOT_UTF8}")
}

pub fn push_path(text: &mut String, identity: &str, shown: &str, quote_space: bool) {
    if git_engine::readable_path(identity).is_some() {
        text.push_str(&crate::output::terminal_safe_field(shown));
    } else {
        push_quoted(text, shown, quote_space);
    }
}

pub fn display_names<'a>(
    identities: impl IntoIterator<Item = &'a String>,
) -> BTreeMap<&'a str, String> {
    identities
        .into_iter()
        .filter_map(|identity| Some((identity.as_str(), git_engine::readable_path(identity)?)))
        .collect()
}
