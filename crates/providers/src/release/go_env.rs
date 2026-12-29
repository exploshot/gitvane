use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use regex::Regex;

const FILE_VARIABLE: &str = "GOENV";
const FILE_DISABLED: &str = "off";
const FILE_IN_CONFIG: &str = "go/env";
const PROXY_VARIABLE: &str = "GOPROXY";
const PATTERN_VARIABLES: [&str; 2] = ["GOPRIVATE", "GONOPROXY"];
const PUBLIC_PROXY: &str = "https://proxy.golang.org";
const UNREADABLE_PATTERNS: [char; 2] = ['[', '\\'];
const MAX_FILE_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Default)]
pub struct GoEnv {
    closed: bool,
    private: Vec<Regex>,
}

impl GoEnv {
    pub fn from_process() -> Self {
        Self::read(|key| std::env::var_os(key).map(|value| value.to_string_lossy().into_owned()))
    }

    pub fn read(variable: impl Fn(&str) -> Option<String>) -> Self {
        let set = |key: &str| variable(key).filter(|value| !value.is_empty());
        let Ok(file) = contents(env_file(&set).as_deref()) else {
            return Self { closed: true, private: Vec::new() };
        };
        let value = |key: &str| {
            set(key).or_else(|| {
                file.lines()
                    .filter_map(|line| line.split_once('='))
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| value.to_owned())
            })
        };
        let mut env = Self {
            closed: value(PROXY_VARIABLE).is_some_and(|list| {
                list.split([',', '|'])
                    .take(1)
                    .any(|first| !first.is_empty() && first.trim_end_matches('/') != PUBLIC_PROXY)
            }),
            private: Vec::new(),
        };
        for patterns in PATTERN_VARIABLES.into_iter().filter_map(value) {
            for pattern in patterns.split(',').map(str::trim).filter(|pattern| !pattern.is_empty())
            {
                let glob = regex::escape(pattern.trim_end_matches('/'))
                    .replace(r"\*", "[^/]*")
                    .replace(r"\?", "[^/]");
                match Regex::new(&format!("^{glob}(?:/|$)")) {
                    Ok(compiled) if !pattern.contains(UNREADABLE_PATTERNS) => {
                        env.private.push(compiled);
                    }
                    _ => env.closed = true,
                }
            }
        }
        env
    }

    pub fn withholds(&self, module: &str) -> bool {
        self.closed || self.private.iter().any(|pattern| pattern.is_match(module))
    }
}

fn env_file(set: &impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Some(named) = set(FILE_VARIABLE) {
        return (named != FILE_DISABLED).then(|| PathBuf::from(named));
    }
    let home = || set("HOME").map(PathBuf::from);
    let config = if cfg!(target_os = "macos") {
        home().map(|home| home.join("Library/Application Support"))
    } else {
        set("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|home| home.join(".config")))
    };
    config.map(|directory| directory.join(FILE_IN_CONFIG))
}

fn contents(path: Option<&Path>) -> io::Result<String> {
    let Some(path) = path else { return Ok(String::new()) };
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error),
    };
    let mut text = String::new();
    file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(text)
}
