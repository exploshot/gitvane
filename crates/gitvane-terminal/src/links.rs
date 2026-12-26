use crate::limits::MAX_LINK_BYTES;

const HTTP_SCHEME: &str = "http://";
const HTTPS_SCHEME: &str = "https://";
const MIN_COMMIT_ID_LEN: usize = 7;
const MAX_COMMIT_ID_LEN: usize = 64;
const PATH_SEPARATOR: char = '/';
const LINE_COLUMN_SEPARATOR: char = ':';

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalLinkKind {
    WebAddress(String),
    CommitId(String),
    FilePath { path: String, line: Option<u32>, column: Option<u32> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalLink {
    pub start_column: u16,
    pub end_column: u16,
    pub kind: TerminalLinkKind,
}

pub(crate) struct ColumnText {
    text: String,
    byte_offsets: Vec<u16>,
}

impl ColumnText {
    pub(crate) fn build(row: &[char]) -> Self {
        let mut text = String::new();
        let mut byte_offsets = Vec::new();
        let mut end_column = 0;
        for (column, character) in row.iter().enumerate() {
            if *character == '\0' {
                end_column = (column + 1) as u16;
                continue;
            }
            if text.len() + character.len_utf8() > MAX_LINK_BYTES {
                break;
            }
            byte_offsets.extend(std::iter::repeat_n(column as u16, character.len_utf8()));
            text.push(*character);
            end_column = (column + 1) as u16;
        }
        byte_offsets.push(end_column);
        Self { text, byte_offsets }
    }

    fn column_for_byte(&self, byte: usize) -> u16 {
        self.byte_offsets[byte]
    }

    pub(crate) fn find_substrings(&self, query: &str) -> Vec<(u16, u16)> {
        if query.is_empty() {
            return Vec::new();
        }
        self.text
            .char_indices()
            .filter(|(start, _)| self.text[*start..].starts_with(query))
            .map(|(start, _)| {
                (self.column_for_byte(start), self.column_for_byte(start + query.len()))
            })
            .collect()
    }
}

fn is_web_address_byte(byte: u8) -> bool {
    byte.is_ascii_graphic()
}

fn find_web_addresses(source: &ColumnText, found: &mut Vec<TerminalLink>) {
    let line = source.text.as_str();
    for scheme in [HTTPS_SCHEME, HTTP_SCHEME] {
        let mut search_from = 0;
        while let Some(relative) = line[search_from..].find(scheme) {
            let start = search_from + relative;
            let bytes = line.as_bytes();
            let mut end = start;
            while end < bytes.len() && is_web_address_byte(bytes[end]) {
                end += 1;
            }
            let token_end =
                line[end..].find(char::is_whitespace).map_or(line.len(), |offset| end + offset);
            let complete_ascii = end == token_end;
            let address = &line[start + scheme.len()..end];
            let authority = address.split(['/', '?', '#']).next();
            let safe_authority =
                authority.is_some_and(|host| !host.is_empty() && !host.contains('@'));
            let boundary = start == 0
                || line[..start].chars().next_back().is_some_and(|character| {
                    character.is_whitespace()
                        || matches!(character, '(' | '[' | '{' | '<' | '\'' | '"')
                });
            if boundary && complete_ascii && safe_authority && end > start + scheme.len() {
                found.push(TerminalLink {
                    start_column: source.column_for_byte(start),
                    end_column: source.column_for_byte(end),
                    kind: TerminalLinkKind::WebAddress(line[start..end].to_owned()),
                });
            }
            search_from = end.max(start + 1);
        }
    }
}

fn is_hex_digit(character: char) -> bool {
    character.is_ascii_hexdigit()
}

fn find_commit_ids(source: &ColumnText, found: &mut Vec<TerminalLink>) {
    let characters: Vec<(usize, char)> = source.text.char_indices().collect();
    let mut index = 0;
    while index < characters.len() {
        if !is_hex_digit(characters[index].1) {
            index += 1;
            continue;
        }
        let start = index;
        while index < characters.len() && is_hex_digit(characters[index].1) {
            index += 1;
        }
        let run_length = index - start;
        let boundary_before = start == 0 || !characters[start - 1].1.is_alphanumeric();
        let boundary_after = index == characters.len() || !characters[index].1.is_alphanumeric();
        if (MIN_COMMIT_ID_LEN..=MAX_COMMIT_ID_LEN).contains(&run_length)
            && boundary_before
            && boundary_after
        {
            let start_byte = characters[start].0;
            let end_byte = match characters.get(index) {
                Some((byte, _)) => *byte,
                None => source.text.len(),
            };
            found.push(TerminalLink {
                start_column: source.column_for_byte(start_byte),
                end_column: source.column_for_byte(end_byte),
                kind: TerminalLinkKind::CommitId(source.text[start_byte..end_byte].to_owned()),
            });
        }
    }
}

fn looks_like_path(word: &str) -> bool {
    word.contains(PATH_SEPARATOR) || word.starts_with("./") || word.starts_with("../")
}

fn split_line_column(word: &str) -> (&str, Option<u32>, Option<u32>) {
    let parts: Vec<&str> = word.split(LINE_COLUMN_SEPARATOR).collect();
    if parts.len() == 3
        && let (Ok(line), Ok(column)) = (parts[1].parse::<u32>(), parts[2].parse::<u32>())
    {
        return (parts[0], Some(line), Some(column));
    }
    if parts.len() == 2
        && let Ok(line) = parts[1].parse::<u32>()
    {
        return (parts[0], Some(line), None);
    }
    (word, None, None)
}

fn find_file_paths(source: &ColumnText, found: &mut Vec<TerminalLink>) {
    let line = source.text.as_str();
    let mut search_from = 0;
    for word in line.split_whitespace() {
        let word_start = match line[search_from..].find(word) {
            Some(relative) => search_from + relative,
            None => break,
        };
        let word_end = word_start + word.len();
        search_from = word_end;
        let trimmed = word.trim_matches(|character: char| {
            character.is_ascii_punctuation()
                && character != '.'
                && character != '/'
                && character != ':'
        });
        if trimmed.contains("://") || !looks_like_path(trimmed) {
            continue;
        }
        let (path, line_number, column_number) = split_line_column(trimmed);
        if path.is_empty() {
            continue;
        }
        found.push(TerminalLink {
            start_column: source.column_for_byte(word_start),
            end_column: source.column_for_byte(word_end),
            kind: TerminalLinkKind::FilePath {
                path: path.to_owned(),
                line: line_number,
                column: column_number,
            },
        });
    }
}

pub(crate) fn links_in_window(cells: &[char], start: u32, columns: u16) -> Vec<TerminalLink> {
    let end = start.saturating_add(u32::from(columns));
    find_links(cells)
        .into_iter()
        .filter_map(|link| {
            let from = u32::from(link.start_column).max(start);
            let to = u32::from(link.end_column).min(end);
            if from >= to {
                return None;
            }
            Some(TerminalLink {
                start_column: u16::try_from(from - start).ok()?,
                end_column: u16::try_from(to - start).ok()?,
                kind: link.kind,
            })
        })
        .collect()
}

pub(crate) fn find_links(row: &[char]) -> Vec<TerminalLink> {
    let source = ColumnText::build(row);
    let mut found = Vec::new();
    find_web_addresses(&source, &mut found);
    find_commit_ids(&source, &mut found);
    find_file_paths(&source, &mut found);
    found
}
