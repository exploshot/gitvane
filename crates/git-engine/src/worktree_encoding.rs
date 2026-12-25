use encoding_rs::Encoding;

const BYTE_ORDER_MARK: char = '\u{feff}';
const LATIN_1: [&str; 3] = ["ISO-8859-1", "ISO8859-1", "LATIN1"];
const DEFAULTS: [&str; 2] = ["UTF-8", "UTF8"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Required,
    Forbidden,
    Written,
}

#[derive(Clone, Copy)]
struct Units {
    label: &'static str,
    bytes: usize,
    little_endian: bool,
    mark: Mark,
}

const UNITS: [Units; 7] = [
    Units { label: "UTF-16", bytes: 2, little_endian: true, mark: Mark::Required },
    Units { label: "UTF-16LE-BOM", bytes: 2, little_endian: true, mark: Mark::Written },
    Units { label: "UTF-16LE", bytes: 2, little_endian: true, mark: Mark::Forbidden },
    Units { label: "UTF-16BE", bytes: 2, little_endian: false, mark: Mark::Forbidden },
    Units { label: "UTF-32", bytes: 4, little_endian: true, mark: Mark::Required },
    Units { label: "UTF-32LE", bytes: 4, little_endian: true, mark: Mark::Forbidden },
    Units { label: "UTF-32BE", bytes: 4, little_endian: false, mark: Mark::Forbidden },
];

pub(crate) fn is_default(label: &str) -> bool {
    named(&DEFAULTS, label)
}

pub(crate) fn decode(label: &str, content: &[u8]) -> Option<Vec<u8>> {
    if let Some(units) = units(label) {
        return units.decode(content).map(String::into_bytes);
    }
    if named(&LATIN_1, label) {
        return Some(content.iter().copied().map(char::from).collect::<String>().into_bytes());
    }
    Encoding::for_label(label.as_bytes())?
        .decode_without_bom_handling_and_without_replacement(content)
        .map(|text| text.into_owned().into_bytes())
}

pub(crate) fn encode(label: &str, content: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(content).ok()?;
    if let Some(units) = units(label) {
        return Some(units.encode(text));
    }
    if named(&LATIN_1, label) {
        return text.chars().map(|character| u8::try_from(character).ok()).collect();
    }
    let (encoded, _, unmappable) = Encoding::for_label(label.as_bytes())?.encode(text);
    (!unmappable).then(|| encoded.into_owned())
}

fn named(labels: &[&str], label: &str) -> bool {
    labels.iter().any(|known| known.eq_ignore_ascii_case(label))
}

fn units(label: &str) -> Option<Units> {
    UNITS.into_iter().find(|units| units.label.eq_ignore_ascii_case(label))
}

impl Units {
    fn decode(mut self, content: &[u8]) -> Option<String> {
        let mark = |little_endian| {
            let units = Self { little_endian, ..self };
            content.starts_with(&units.character(BYTE_ORDER_MARK)).then_some(units)
        };
        let marked = mark(true).or_else(|| mark(false));
        let content = match (self.mark, marked) {
            (Mark::Forbidden, Some(_)) | (Mark::Required | Mark::Written, None) => return None,
            (Mark::Forbidden, None) => content,
            (Mark::Required | Mark::Written, Some(units)) => {
                self = units;
                &content[self.bytes..]
            }
        };
        if content.len() % self.bytes != 0 {
            return None;
        }
        let values = content.chunks_exact(self.bytes).map(|unit| {
            let join = |value: u32, byte: &u8| value << u8::BITS | u32::from(*byte);
            if self.little_endian {
                unit.iter().rev().fold(0, join)
            } else {
                unit.iter().fold(0, join)
            }
        });
        if self.bytes == size_of::<u16>() {
            char::decode_utf16(values.map(|value| value as u16)).collect::<Result<_, _>>().ok()
        } else {
            values.map(char::from_u32).collect()
        }
    }

    fn encode(self, text: &str) -> Vec<u8> {
        let mark = (self.mark != Mark::Forbidden).then_some(BYTE_ORDER_MARK);
        mark.into_iter()
            .chain(text.chars())
            .flat_map(|character| self.character(character))
            .collect()
    }

    fn character(self, character: char) -> Vec<u8> {
        let mut pair = [0; 2];
        let values: Vec<u32> = if self.bytes == size_of::<u16>() {
            character.encode_utf16(&mut pair).iter().map(|unit| u32::from(*unit)).collect()
        } else {
            vec![u32::from(character)]
        };
        values
            .into_iter()
            .flat_map(|value| {
                let bytes = value.to_be_bytes();
                let mut unit = bytes[bytes.len() - self.bytes..].to_vec();
                if self.little_endian {
                    unit.reverse();
                }
                unit
            })
            .collect()
    }
}
