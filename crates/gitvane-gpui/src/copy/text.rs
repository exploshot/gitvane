use std::sync::LazyLock;

pub const DOT_SEPARATOR: &str = " · ";
pub const LIST_SEPARATOR: &str = ", ";

const HOME_VARIABLE: &str = "HOME";
const HOME_MARK: &str = "~";

pub const MARKDOWN_NOTE: &str = "Note";
pub const MARKDOWN_TIP: &str = "Tip";
pub const MARKDOWN_IMPORTANT: &str = "Important";
pub const MARKDOWN_WARNING: &str = "Warning";
pub const MARKDOWN_CAUTION: &str = "Caution";
pub const MARKDOWN_CALLOUT_INVALID: &str = "Could not render the Markdown callout";
pub const MARKDOWN_REMOTE_IMAGE_BLOCKED: &str = "Pictures in release notes are not loaded";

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
    format!("{connection_id} ({})", super::UNAVAILABLE_ACCOUNT)
}

pub fn model_cli_missing(name: &str) -> String {
    format!(
        "{name} {}{}{}",
        super::MODEL_CLI_MISSING,
        super::DOT_SEPARATOR,
        super::MODEL_INSTALL_GUIDANCE
    )
}

pub fn model_disabled_running(running: usize) -> String {
    format!(
        "{}{}{}",
        super::EFFECT_DISABLED,
        super::DOT_SEPARATOR,
        super::model_count(running, super::MODEL_RUNNING)
    )
}

pub const STORED_SIGN_IN_AGAIN: &str = "Sign in again";
pub const STORED_SEPARATOR: &str = " · ";
pub const STORED_COPY_READ_FAILED: &str = "Could not read the stored copy";
pub const STORED_COPY_WRITE_FAILED: &str = "Could not keep a copy for offline reading";
pub const STORED_COPY_SWEEP_FAILED: &str = "Could not delete copies of removed accounts";

pub fn stored_from(age: &str) -> String {
    format!("Stored copy from {age}")
}
