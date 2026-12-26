use crate::reply::{Failure, Output};
use gitvane_core::app_update::{
    NIX_FLAKE_INPUT_UPDATE, NIX_RUNNABLE_UPDATES, RELEASE_TAG, UpdateCheck, UpdateWay,
    check_for_update,
};
use serde::Serialize;

const COMMAND: &str = "version";
const LOCAL_BUILD: &str = "local build without a release tag; no version check is made";
const UP_TO_DATE: &str = "this is the newest version";
const NOT_PUBLISHED: &str = "no releases are published";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    version: &'static str,
    release_tag: Option<&'static str>,
    available: Option<String>,
    way: Option<String>,
}

fn way_text(way: &UpdateWay) -> String {
    match way {
        UpdateWay::DiskImage(address)
        | UpdateWay::DebianPackage(address)
        | UpdateWay::ReleasePage(address) => address.clone(),
        UpdateWay::NixStore => NIX_RUNNABLE_UPDATES
            .into_iter()
            .chain([NIX_FLAKE_INPUT_UPDATE])
            .map(|(how, command)| format!("{how}: {command}"))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

pub async fn run(check: bool) -> Result<Output, Failure> {
    let mut report = Version {
        version: crate::version_label(),
        release_tag: RELEASE_TAG,
        available: None,
        way: None,
    };
    let mut text = format!("{}\n", report.version);
    if check {
        let line = match RELEASE_TAG {
            None => LOCAL_BUILD.to_owned(),
            Some(tag) => match check_for_update(tag).await? {
                UpdateCheck::UpToDate => UP_TO_DATE.to_owned(),
                UpdateCheck::NotPublished => NOT_PUBLISHED.to_owned(),
                UpdateCheck::Available(update) => {
                    let way = way_text(&update.way);
                    let line = format!("{} available: {way}", update.version);
                    report.available = Some(update.version);
                    report.way = Some(way);
                    line
                }
            },
        };
        text.push_str(&line);
        text.push('\n');
    }
    Output::new(COMMAND, &report, text)
}
