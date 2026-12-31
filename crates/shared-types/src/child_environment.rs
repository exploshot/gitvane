use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::process::Command;

pub const OWN_VARIABLES_MARKER: &str = "GITVANE_DRAWING_VARIABLES";
pub const USER_VALUE_PREFIX: &str = "GITVANE_USER_";
pub const DRAWING_VARIABLES: [&str; 4] = [
    "VK_DRIVER_FILES",
    "__EGL_VENDOR_LIBRARY_FILENAMES",
    "LIBGL_DRIVERS_PATH",
    "GBM_BACKENDS_PATH",
];

pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    clean(&mut command);
    command
}

pub fn clean(command: &mut Command) {
    for (name, value) in changes(|name| std::env::var_os(name)) {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
}

pub fn inherited() -> Vec<(OsString, OsString)> {
    cleaned(std::env::vars_os())
}

pub fn cleaned(
    variables: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut variables: BTreeMap<OsString, OsString> = variables.into_iter().collect();
    let changes = changes(|name| variables.get(OsStr::new(name)).cloned());
    for (name, value) in changes {
        match value {
            Some(value) => variables.insert(name.into(), value),
            None => variables.remove(OsStr::new(&name)),
        };
    }
    variables.into_iter().collect()
}

fn changes(lookup: impl Fn(&str) -> Option<OsString>) -> Vec<(String, Option<OsString>)> {
    let Some(marker) = lookup(OWN_VARIABLES_MARKER) else {
        return Vec::new();
    };
    let marked = marker.to_string_lossy();
    let mut changes = vec![(OWN_VARIABLES_MARKER.to_owned(), None)];
    for name in DRAWING_VARIABLES {
        if marked.split_whitespace().any(|own| own == name) {
            let saved = format!("{USER_VALUE_PREFIX}{name}");
            changes.push((name.to_owned(), lookup(&saved)));
            changes.push((saved, None));
        }
    }
    changes
}
