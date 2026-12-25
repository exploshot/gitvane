use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

const GITVANE_PREFIX: &str = "GITVANE_";
const WINDOW_VARIABLES: [&str; 15] = [
    "XDG_ACTIVATION_TOKEN",
    "DESKTOP_STARTUP_ID",
    "WINDOWID",
    "TERM_SESSION_ID",
    "COLUMNS",
    "LINES",
    "TMUX",
    "TMUX_PANE",
    "KITTY_WINDOW_ID",
    "KITTY_LISTEN_ON",
    "WEZTERM_PANE",
    "ITERM_SESSION_ID",
    "COLORFGBG",
    "TERMINFO",
    "TERMINFO_DIRS",
];
const PATH_VARIABLE: &str = "PATH";
const PATH_SEPARATOR: char = ':';
const TERM_VARIABLE: &str = "TERM";
const TERM_VALUE: &str = "xterm-256color";
const COLORTERM_VARIABLE: &str = "COLORTERM";
const COLORTERM_VALUE: &str = "truecolor";
const TERM_PROGRAM_VARIABLE: &str = "TERM_PROGRAM";
const TERM_PROGRAM_VALUE: &str = "GitVane";
const TERM_PROGRAM_VERSION_VARIABLE: &str = "TERM_PROGRAM_VERSION";
const TERM_PROGRAM_VERSION_VALUE: &str = env!("CARGO_PKG_VERSION");

fn is_removed_name(name: &OsStr) -> bool {
    name.as_bytes().starts_with(GITVANE_PREFIX.as_bytes())
        || WINDOW_VARIABLES.iter().any(|removed| name == OsStr::new(removed))
}

fn filtered_path(value: &OsStr) -> OsString {
    use std::os::unix::ffi::OsStringExt;

    let mut filtered = Vec::new();
    for part in value.as_bytes().split(|byte| *byte == PATH_SEPARATOR as u8) {
        if !part.is_empty() && std::path::Path::new(OsStr::from_bytes(part)).is_absolute() {
            if !filtered.is_empty() {
                filtered.push(PATH_SEPARATOR as u8);
            }
            filtered.extend_from_slice(part);
        }
    }
    OsString::from_vec(filtered)
}

pub(crate) fn build_environment(
    inherited: impl Iterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut variables: Vec<(OsString, OsString)> = inherited
        .filter(|(name, _)| !is_removed_name(name))
        .map(|(name, value)| {
            if name == OsStr::new(PATH_VARIABLE) {
                (name, filtered_path(&value))
            } else {
                (name, value)
            }
        })
        .collect();
    variables.retain(|(name, _)| {
        name != OsStr::new(TERM_VARIABLE) && name != OsStr::new(COLORTERM_VARIABLE)
    });
    variables.retain(|(name, _)| {
        name != OsStr::new(TERM_PROGRAM_VARIABLE)
            && name != OsStr::new(TERM_PROGRAM_VERSION_VARIABLE)
    });
    variables.push((TERM_VARIABLE.into(), TERM_VALUE.into()));
    variables.push((COLORTERM_VARIABLE.into(), COLORTERM_VALUE.into()));
    variables.push((TERM_PROGRAM_VARIABLE.into(), TERM_PROGRAM_VALUE.into()));
    variables.push((TERM_PROGRAM_VERSION_VARIABLE.into(), TERM_PROGRAM_VERSION_VALUE.into()));
    variables
}
