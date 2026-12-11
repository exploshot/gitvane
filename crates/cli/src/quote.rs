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
