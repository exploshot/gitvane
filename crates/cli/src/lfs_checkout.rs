use crate::data_dir;
use crate::reply::{Failure, Output};
use gitvane_core::lfs_checkout::{
    LfsReports, LfsTransfer, install_lfs_checkout, left_pointer_lines,
};
use shared_errors::Error;
use std::io::IsTerminal;
use std::sync::{Arc, Mutex, MutexGuard};

const LEFT_AS_POINTERS: &str = "these Git LFS files stayed pointers";
const BYTES_PER_MEBIBYTE: u64 = 1024 * 1024;

static LEFT: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn left() -> MutexGuard<'static, Vec<String>> {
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
            left: Box::new(|_, files| left().extend(left_pointer_lines(&files))),
        },
    )
}

fn announce(transfer: &LfsTransfer) {
    if std::io::stderr().is_terminal() {
        let size = transfer.bytes.div_ceil(BYTES_PER_MEBIBYTE);
        eprintln!("downloading {} Git LFS files ({size} MiB)", transfer.objects);
    }
}

pub fn take_left_files() -> Option<String> {
    let mut lines = std::mem::take(&mut *left());
    lines.sort();
    lines.dedup();
    (!lines.is_empty()).then(|| format!("{LEFT_AS_POINTERS}:\n{}", lines.join("\n")))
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
