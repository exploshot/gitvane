use std::collections::BTreeMap;

use shared_errors::Error;

pub const ATTRIBUTES: [&str; 3] = ["what", "change", "default"];
const ONE: &str = "[one]";
const OTHER: &str = "*[other]";
const QUOTED: [(&str, &str); 3] = [(r#""{"}"#, "{"), (r#""}"}"#, "}"), (r#"" "}"#, " ")];

#[derive(Debug, PartialEq, Eq)]
pub enum Part {
    Literal(String),
    Variable(String),
    Plural { variable: String, one: Vec<Part>, other: Vec<Part> },
}

pub type Message = Vec<Part>;

pub(crate) fn refused(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

pub fn parse(source: &str) -> Result<BTreeMap<String, Message>, Error> {
    let mut blocks: Vec<String> = Vec::new();
    for line in source.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with([' ', '}']) {
            let block = blocks.last_mut().ok_or_else(|| refused(format!("no key: {line}")))?;
            block.push('\n');
            block.push_str(line);
        } else {
            blocks.push(line.to_string());
        }
    }
    let mut messages = BTreeMap::new();
    for block in &blocks {
        let (key, value) =
            block.split_once('=').ok_or_else(|| refused(format!("no '=': {block}")))?;
        let key = name(key.trim(), '-')?;
        for (key, value) in entries(&key, value)? {
            let message = parts(value).map_err(|error| refused(format!("{key}: {error}")))?;
            if message.is_empty() {
                return Err(refused(format!("{key}: empty text")));
            }
            if messages.insert(key.clone(), message).is_some() {
                return Err(refused(format!("{key}: defined twice")));
            }
        }
    }
    Ok(messages)
}

fn entries<'a>(key: &str, source: &'a str) -> Result<Vec<(String, &'a str)>, Error> {
    let value = source.trim();
    let own_line = source.trim_start_matches([' ', '\t']).starts_with('\n');
    if !(own_line && value.starts_with('.')) {
        return Ok(vec![(key.into(), value)]);
    }
    let lines: Vec<&str> = value.lines().map(str::trim).collect();
    let refusal = || refused(format!("{key}: needs the attributes {ATTRIBUTES:?} in order"));
    if lines.len() != ATTRIBUTES.len() {
        return Err(refusal());
    }
    let mut found = Vec::new();
    for (line, attribute) in lines.into_iter().zip(ATTRIBUTES) {
        let (head, text) = line.split_once('=').ok_or_else(refusal)?;
        if head.trim().strip_prefix('.') != Some(attribute) {
            return Err(refusal());
        }
        found.push((format!("{key}.{attribute}"), text.trim()));
    }
    Ok(found)
}

fn name(source: &str, separator: char) -> Result<String, Error> {
    let allowed =
        |next: char| next.is_ascii_lowercase() || next.is_ascii_digit() || next == separator;
    if source.starts_with(|first: char| first.is_ascii_lowercase()) && source.chars().all(allowed) {
        Ok(source.into())
    } else {
        Err(refused(format!("invalid name '{source}'")))
    }
}

fn parts(source: &str) -> Result<Message, Error> {
    let mut found = Vec::new();
    let mut rest = source;
    while let Some((before, after)) = rest.split_once('{') {
        literal(&mut found, before)?;
        let quoted =
            QUOTED.iter().find_map(|(quoted, text)| Some((text, after.strip_prefix(quoted)?)));
        rest = match quoted {
            Some((text, behind)) => {
                found.push(Part::Literal((*text).into()));
                behind
            }
            None => {
                let (inside, behind) = closing(after)?;
                found.push(placeable(inside.trim())?);
                behind
            }
        };
    }
    literal(&mut found, rest)?;
    Ok(found)
}

fn literal(found: &mut Message, text: &str) -> Result<(), Error> {
    if text.contains(['}', '\n']) {
        return Err(refused("unexpected '}' or line break"));
    }
    if !text.is_empty() {
        found.push(Part::Literal(text.into()));
    }
    Ok(())
}

fn closing(source: &str) -> Result<(&str, &str), Error> {
    let mut depth = 0_usize;
    for (at, next) in source.char_indices() {
        match next {
            '{' => depth += 1,
            '}' if depth == 0 => {
                let (inside, behind) = source.split_at(at);
                let mut after = behind.chars();
                after.next();
                return Ok((inside, after.as_str()));
            }
            '}' => depth -= 1,
            _ => {}
        }
    }
    Err(refused("missing '}'"))
}

fn placeable(source: &str) -> Result<Part, Error> {
    let (head, variants) = match source.split_once("->") {
        Some((head, variants)) => (head.trim(), Some(variants)),
        None => (source, None),
    };
    let variable = head.strip_prefix('$').ok_or_else(|| refused(format!("no '$': {head}")))?;
    let variable = name(variable, '_')?;
    let Some(variants) = variants else {
        return Ok(Part::Variable(variable));
    };
    let lines: Vec<&str> =
        variants.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    let [one, other] = lines.as_slice() else {
        return Err(refused(format!("'{variable}' needs one line each for {ONE} and {OTHER}")));
    };
    let variant = |line: &str, label: &str| -> Result<Message, Error> {
        let text = line.strip_prefix(label).ok_or_else(|| refused(format!("expected {label}")))?;
        parts(text.trim())
    };
    Ok(Part::Plural { one: variant(one, ONE)?, other: variant(other, OTHER)?, variable })
}
