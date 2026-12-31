use std::path::Path;
use std::process::ExitCode;

use webview_wire::{HelperToApp, PageUnavailable};
use webview_wpe::channel::{self, Channel, Opening};
use webview_wpe::environment::PrivateDirectory;
use webview_wpe::error::Result;
use webview_wpe::frames::FrameMemory;
use webview_wpe::{isolation, page};

const FILE_SYSTEM_ROOT: &str = "/";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gitvane-webview: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    channel::keep_descriptors_from_children()?;
    let (channel, memory) = channel::take_standard_streams()?;
    let opening = channel.opening()?;
    let outcome = show(&channel, &memory, opening);
    if let Err(error) = &outcome
        && let Some(reason) = PageUnavailable::reason_of(error)
    {
        channel.send(&HelperToApp::Unavailable { reason })?;
    }
    outcome
}

fn show(channel: &Channel, memory: &FrameMemory, opening: Opening) -> Result<()> {
    if isolation::inside_container(Path::new(FILE_SYSTEM_ROOT))? {
        return Err(PageUnavailable::Sandbox.into());
    }
    let directory = PrivateDirectory::create()?;
    directory.replace_environment();
    isolation::probe_sandbox()?;
    page::show(channel, memory, opening, directory.path())
}
