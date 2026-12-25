use crate::data_dir;
use crate::reply::{Failure, Output};
use git_engine::{LeftPointer, LfsPermission};
use gitvane_core::lfs_checkout::{
    LfsReports, LfsTransfer, install_lfs_checkout, left_pointer_lines, split_questions,
};
use shared_errors::Error;
use std::io::IsTerminal;
use std::sync::{Arc, Mutex, MutexGuard};

const LEFT_AS_POINTERS: &str = "these Git LFS files stayed pointers";
const ALLOWED_BY: &str = "to download them this once, run";
const PULL_COMMAND: &str = "gv lfs pull";
const QUOTE: char = '\'';
const QUOTED_QUOTE: &str = "'\\''";
const BYTES_PER_MEBIBYTE: u64 = 1024 * 1024;

struct Left {
    files: Vec<String>,
    permissions: Vec<String>,
}

static LEFT: Mutex<Left> = Mutex::new(Left { files: Vec::new(), permissions: Vec::new() });

fn left() -> MutexGuard<'static, Left> {
    match LEFT.lock() {
        Ok(left) => left,
        Err(poisoned) => poisoned.into_inner(),
    }
}

pub fn install() -> Result<(), Error> {
    install_lfs_checkout(
        Box::new(|| Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))),
        std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
        LfsReports {
            started: Box::new(|transfer| announce(&transfer)),
            left: Box::new(|_, files| remember(files)),
        },
    )
}

fn remember(files: Vec<LeftPointer>) {
    let mut left = left();
    left.files.extend(left_pointer_lines(&files));
    let (questions, _) = split_questions(files);
    left.permissions.extend(questions.iter().map(|question| permission_line(&question.permission)));
}

pub fn permission_line(permission: &LfsPermission) -> String {
    let flag = match permission {
        LfsPermission::Server(_) => "--allow-server",
        LfsPermission::Storage(_) => "--allow-storage",
    };
    let origin = permission.origin().replace(QUOTE, QUOTED_QUOTE);
    format!("{ALLOWED_BY}: {PULL_COMMAND} {flag} {QUOTE}{origin}{QUOTE}")
}

fn announce(transfer: &LfsTransfer) {
    if std::io::stderr().is_terminal() {
        let size = transfer.bytes.div_ceil(BYTES_PER_MEBIBYTE);
        eprintln!("downloading {} Git LFS files ({size} MiB)", transfer.objects);
    }
}

pub fn take_left_files() -> Option<String> {
    let (mut files, mut permissions) = {
        let mut left = left();
        (std::mem::take(&mut left.files), std::mem::take(&mut left.permissions))
    };
    for lines in [&mut files, &mut permissions] {
        lines.sort();
        lines.dedup();
    }
    (!files.is_empty()).then(|| {
        files.append(&mut permissions);
        format!("{LEFT_AS_POINTERS}:\n{}", files.join("\n"))
    })
}

pub async fn naming_left_files(
    run: impl Future<Output = Result<Output, Failure>>,
) -> Result<Output, Failure> {
    let outcome = run.await;
    let Some(named) = take_left_files() else { return outcome };
    match outcome {
        Ok(output) => {
            let warning = match output.warning() {
                Some(warning) => format!("{warning}\n{named}"),
                None => named,
            };
            Ok(output.with_warning(Some(warning)))
        }
        Err(failure) => {
            eprintln!("{}", crate::output::terminal_safe(&named));
            Err(failure)
        }
    }
}
