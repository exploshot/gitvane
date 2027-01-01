use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use shared_errors::Error;

use crate::pattern::{ATTRIBUTES, Message, Part, parse, refused};

const EXTENSION: &str = "ftl";
const ENGLISH: &str = "en";
const GERMAN: &str = "de";

pub fn build(locales: &Path, output: &Path) -> Result<(), Error> {
    let english = read(&locales.join(ENGLISH))?;
    let german = read(&locales.join(GERMAN))?;
    fs::write(output, generate(&english, &german)?).map_err(|error| file(output, &error))
}

pub fn build_table(source: &Path, output: &Path) -> Result<(), Error> {
    let source = fs::read_to_string(source).map_err(|error| file(source, &error))?;
    fs::write(output, table(&source)?).map_err(|error| file(output, &error))
}

pub fn build_german(source: &Path, output: &Path) -> Result<(), Error> {
    let source = fs::read_to_string(source).map_err(|error| file(source, &error))?;
    fs::write(output, generate(&source, "")?).map_err(|error| file(output, &error))
}

fn table(source: &str) -> Result<String, Error> {
    let mut rows = String::new();
    for (key, message) in &parse(source)? {
        let [Part::Literal(text)] = message.as_slice() else {
            return Err(refused(format!("{key}: a note takes no argument")));
        };
        rows.push_str(&format!("({key:?}, {text:?}),\n"));
    }
    Ok(format!("pub(super) const NOTES: &[(&str, &str)] = &[\n{rows}];\n"))
}

fn file(path: &Path, error: &std::io::Error) -> Error {
    refused(format!("{}: {error}", path.display()))
}

fn read(folder: &Path) -> Result<String, Error> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(folder).map_err(|error| file(folder, &error))? {
        let path = entry.map_err(|error| file(folder, &error))?.path();
        if path.extension().is_some_and(|extension| extension == EXTENSION) {
            paths.push(path);
        }
    }
    if paths.is_empty() {
        return Err(refused(format!("{}: no language files", folder.display())));
    }
    paths.sort();
    let mut source = String::new();
    for path in paths {
        source.push_str(&fs::read_to_string(&path).map_err(|error| file(&path, &error))?);
        source.push('\n');
    }
    Ok(source)
}

pub fn generate(english: &str, german: &str) -> Result<String, Error> {
    let english = parse(english)?;
    let german = parse(german)?;
    if let Some(key) = german.keys().find(|key| !english.contains_key(*key)) {
        return Err(refused(format!("{key}: German text without an English one")));
    }
    let mut code = String::new();
    for (key, message) in &english {
        let translated = german.get(key).filter(|translated| *translated != message);
        let expected = parameters(message);
        if let Some(translated) = translated {
            let unknown = parameters(translated).into_iter().find(|(name, plural)| {
                !expected.iter().any(|(known, numeric)| known == name && (*numeric || !*plural))
            });
            if let Some((name, _)) = unknown {
                return Err(refused(format!("{key}: German argument '{name}' does not fit")));
            }
        }
        let name = key.replace(['-', '.'], "_");
        if let Some((group, _)) = key.split_once('.') {
            if !expected.is_empty() {
                return Err(refused(format!("{key}: an attribute takes no argument")));
            }
            code.push_str(&constant(key, &name, message, translated));
            if key.ends_with(ATTRIBUTES[ATTRIBUTES.len() - 1]) {
                code.push_str(&about(group));
            }
        } else if expected.is_empty() {
            code.push_str(&constant(key, &name, message, translated));
        } else {
            code.push_str(&function(&name, &expected, message, translated));
        }
    }
    Ok(code)
}

fn constant(key: &str, name: &str, english: &Message, german: Option<&Message>) -> String {
    let plain = |message: &Message| {
        message
            .iter()
            .filter_map(|part| match part {
                Part::Literal(text) => Some(text.as_str()),
                Part::Variable(_) | Part::Plural { .. } => None,
            })
            .collect::<String>()
    };
    let source = plain(english);
    let translated = german.map_or_else(|| source.clone(), plain);
    format!(
        "pub const {}: ::texts::Text = ::texts::Text::new(&::texts::Entry {{ \
         key: {key:?}, english: {source:?}, german: {translated:?} }});\n",
        name.to_ascii_uppercase()
    )
}

fn about(group: &str) -> String {
    let name = group.replace('-', "_").to_ascii_uppercase();
    let lines = ATTRIBUTES.map(|attribute| format!("{name}_{}", attribute.to_ascii_uppercase()));
    format!("pub const {name}: [::texts::Text; {}] = [{}];\n", lines.len(), lines.join(", "))
}

fn function(
    name: &str,
    parameters: &[(String, bool)],
    english: &Message,
    german: Option<&Message>,
) -> String {
    let arguments: Vec<String> = parameters
        .iter()
        .map(|(parameter, plural)| {
            let bound = if *plural { "::texts::Number" } else { "::std::fmt::Display" };
            format!("{parameter}: impl {bound}")
        })
        .collect();
    let body = match german {
        Some(german) => format!(
            "match ::texts::language() {{ ::texts::Language::English => {}, \
             ::texts::Language::German => {} }}",
            expression(english),
            expression(german)
        ),
        None => expression(english),
    };
    format!("pub fn {name}({}) -> String {{ {body} }}\n", arguments.join(", "))
}

fn parameters(message: &Message) -> Vec<(String, bool)> {
    fn add(found: &mut Vec<(String, bool)>, name: &str, plural: bool) {
        match found.iter_mut().find(|(known, _)| known == name) {
            Some((_, numeric)) => *numeric |= plural,
            None => found.push((name.into(), plural)),
        }
    }
    fn walk(found: &mut Vec<(String, bool)>, message: &[Part]) {
        for part in message {
            match part {
                Part::Literal(_) => {}
                Part::Variable(name) => add(found, name, false),
                Part::Plural { variable, one, other } => {
                    walk(found, one);
                    walk(found, other);
                    add(found, variable, true);
                }
            }
        }
    }
    let mut found = Vec::new();
    walk(&mut found, message);
    found
}

fn expression(message: &[Part]) -> String {
    match message {
        [Part::Literal(text)] => format!("::std::string::String::from({text:?})"),
        [Part::Variable(name)] => format!("{name}.to_string()"),
        [Part::Plural { variable, one, other }] => plural(variable, one, other),
        parts => {
            let mut pattern = String::new();
            let mut arguments = BTreeMap::new();
            for (position, part) in parts.iter().enumerate() {
                match part {
                    Part::Literal(text) => {
                        pattern.push_str(&text.replace('{', "{{").replace('}', "}}"))
                    }
                    Part::Variable(name) => pattern.push_str(&format!("{{{name}}}")),
                    Part::Plural { variable, one, other } => {
                        let name = format!("choice_{position}");
                        pattern.push_str(&format!("{{{name}}}"));
                        arguments.insert(name, plural(variable, one, other));
                    }
                }
            }
            let named: String =
                arguments.iter().map(|(name, value)| format!(", {name} = {value}")).collect();
            format!("format!({pattern:?}{named})")
        }
    }
}

fn plural(variable: &str, one: &[Part], other: &[Part]) -> String {
    if one == other {
        return format!("{{ let _ = {variable}; {} }}", expression(one));
    }
    format!(
        "if ::texts::Number::is_one({variable}) {{ {} }} else {{ {} }}",
        expression(one),
        expression(other)
    )
}
