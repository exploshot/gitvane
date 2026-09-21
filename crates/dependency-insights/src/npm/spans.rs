use std::collections::BTreeMap;

use shared_types::dependency_insights::SourceSpan;

use super::DEPENDENCY_SECTIONS;

const JSON_QUOTE_BYTES: usize = 1;
const JSON_ESCAPE_BYTES: usize = 2;
const SOURCE_POSITION_BASE: usize = 1;
const DIRECT_DEPENDENCY_DEPTH: usize = 2;

type SpanMap = BTreeMap<(String, String), SourceSpan>;

pub(super) fn dependency_spans(bytes: &[u8]) -> Option<SpanMap> {
    let mut line_starts = vec![0];
    line_starts.extend(
        bytes
            .iter()
            .enumerate()
            .filter_map(|(offset, byte)| (*byte == b'\n').then_some(offset + SOURCE_POSITION_BASE)),
    );
    let mut scanner = Scanner { bytes, position: 0, spans: BTreeMap::new(), line_starts };
    scanner.value(&mut Vec::new())?;
    Some(scanner.spans)
}

struct Scanner<'a> {
    bytes: &'a [u8],
    position: usize,
    spans: SpanMap,
    line_starts: Vec<usize>,
}

impl Scanner<'_> {
    fn whitespace(&mut self) {
        while self.bytes.get(self.position).is_some_and(u8::is_ascii_whitespace) {
            self.position += 1;
        }
    }

    fn string(&mut self) -> Option<(String, usize, usize)> {
        self.whitespace();
        if *self.bytes.get(self.position)? != b'"' {
            return None;
        }
        let start = self.position;
        self.position += JSON_QUOTE_BYTES;
        loop {
            match *self.bytes.get(self.position)? {
                b'\\' => self.position += JSON_ESCAPE_BYTES,
                b'"' => {
                    self.position += JSON_QUOTE_BYTES;
                    let decoded = serde_json::from_slice(&self.bytes[start..self.position]).ok()?;
                    return Some((
                        decoded,
                        start + JSON_QUOTE_BYTES,
                        self.position - JSON_QUOTE_BYTES,
                    ));
                }
                _ => self.position += 1,
            }
        }
    }

    fn value(&mut self, path: &mut Vec<String>) -> Option<()> {
        self.whitespace();
        match *self.bytes.get(self.position)? {
            b'{' => {
                self.position += 1;
                self.whitespace();
                if self.bytes.get(self.position) == Some(&b'}') {
                    self.position += 1;
                    return Some(());
                }
                loop {
                    let (key, _, _) = self.string()?;
                    self.whitespace();
                    if *self.bytes.get(self.position)? != b':' {
                        return None;
                    }
                    self.position += 1;
                    path.push(key);
                    self.value(path)?;
                    path.pop()?;
                    self.whitespace();
                    let delimiter = *self.bytes.get(self.position)?;
                    self.position += 1;
                    match delimiter {
                        b'}' => break,
                        b',' => {}
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.position += 1;
                self.whitespace();
                if self.bytes.get(self.position) == Some(&b']') {
                    self.position += 1;
                    return Some(());
                }
                loop {
                    path.push(String::new());
                    self.value(path)?;
                    path.pop()?;
                    self.whitespace();
                    let delimiter = *self.bytes.get(self.position)?;
                    self.position += 1;
                    match delimiter {
                        b']' => break,
                        b',' => {}
                        _ => return None,
                    }
                }
            }
            b'"' => {
                let (_, start, end) = self.string()?;
                if path.len() == DIRECT_DEPENDENCY_DEPTH
                    && DEPENDENCY_SECTIONS.contains(&path[0].as_str())
                {
                    let line = self.line_starts.partition_point(|offset| *offset <= start);
                    let line_start =
                        self.line_starts.get(line.checked_sub(SOURCE_POSITION_BASE)?)?;
                    let column = start - line_start + SOURCE_POSITION_BASE;
                    self.spans.insert(
                        (path[0].clone(), path[1].clone()),
                        SourceSpan {
                            byte_start: start.try_into().ok()?,
                            byte_end: end.try_into().ok()?,
                            line: line.try_into().ok()?,
                            column: column.try_into().ok()?,
                        },
                    );
                }
            }
            _ => {
                while self.bytes.get(self.position).is_some_and(|byte| {
                    !byte.is_ascii_whitespace() && !matches!(byte, b',' | b']' | b'}')
                }) {
                    self.position += 1;
                }
            }
        }
        Some(())
    }
}
