use crate::symbols::{DOT_SEPARATOR, HOME_MARK};
use std::sync::LazyLock;

const HOME_VARIABLE: &str = "HOME";

static HOME: LazyLock<Option<std::path::PathBuf>> =
    LazyLock::new(|| std::env::var_os(HOME_VARIABLE).map(std::path::PathBuf::from));

pub fn as_sentence(text: &str) -> String {
    let first = text.chars().next().into_iter().flat_map(char::to_uppercase);
    first.chain(text.chars().skip(1)).chain(['.']).collect()
}

pub fn home_relative(path: impl AsRef<std::path::Path>) -> String {
    let path = path.as_ref();
    let below = HOME
        .as_deref()
        .filter(|home| home.parent().is_some())
        .and_then(|home| path.strip_prefix(home).ok());
    match below {
        Some(rest) if rest.as_os_str().is_empty() => HOME_MARK.to_string(),
        Some(rest) => format!("{HOME_MARK}{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => path.display().to_string(),
    }
}

pub fn hide_home(line: &str) -> String {
    match HOME.as_deref().filter(|home| home.parent().is_some()).and_then(std::path::Path::to_str) {
        Some(home) => line.replace(home, HOME_MARK),
        None => line.to_owned(),
    }
}

pub fn labelled(label: impl std::fmt::Display, value: impl std::fmt::Display) -> String {
    format!("{label}: {value}")
}

pub fn unavailable_account(connection_id: &str) -> String {
    format!("{connection_id} ({})", super::COMMON_UNAVAILABLE_2)
}

pub fn model_disabled_running(running: usize) -> String {
    format!(
        "{}{}{}",
        super::EFFECT_DISABLED,
        DOT_SEPARATOR,
        super::model_count(running, super::MODEL_RUNNING.as_str())
    )
}
