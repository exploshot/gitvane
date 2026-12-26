use crate::data_dir;
use crate::reply::{Failure, Output};
use clap::ValueEnum;
use gitvane_core::app_update::{
    NIX_FLAKE_INPUT_UPDATE, NIX_RUNNABLE_UPDATES, RELEASE_TAG, UpdateCheck, UpdateWay,
    automatic_check, awaits_stable, change_update_preferences, check_for_update,
    saved_update_preferences, set_automatic_check, update_channel,
};
use serde::Serialize;
use shared_types::app_update::UpdateChannel;

const COMMAND: &str = "version";
const LOCAL_BUILD: &str = "local build without a release tag; no version check is made";
const UP_TO_DATE: &str = "this is the newest version";
const NOT_PUBLISHED: &str = "no releases are published";
const WAITS_FOR_STABLE: &str = "the next stable version is offered when it is newer than this beta";
const CHECK_OFF: &str =
    "checking for new versions is off; turn it on with gv version --automatic on";

fn channel_name(channel: UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => "stable",
        UpdateChannel::Beta => "beta",
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    version: &'static str,
    release_tag: Option<&'static str>,
    available: Option<String>,
    way: Option<String>,
    automatic: Option<bool>,
    channel: Option<UpdateChannel>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ChannelChoice {
    Stable,
    Beta,
}

impl From<ChannelChoice> for UpdateChannel {
    fn from(choice: ChannelChoice) -> Self {
        match choice {
            ChannelChoice::Stable => Self::Stable,
            ChannelChoice::Beta => Self::Beta,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CheckSwitch {
    On,
    Off,
}

#[derive(Debug, Clone, Copy)]
struct Choices {
    automatic: bool,
    saved_channel: Option<UpdateChannel>,
}

fn choices(
    channel: Option<ChannelChoice>,
    automatic: Option<CheckSwitch>,
) -> Result<Choices, Failure> {
    let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    if let Some(switch) = automatic {
        set_automatic_check(&store, switch == CheckSwitch::On)?;
    }
    let preferences = match channel {
        Some(choice) => change_update_preferences(&store, |preferences| {
            preferences.channel = Some(choice.into());
        })?,
        None => saved_update_preferences(&store)?,
    };
    Ok(Choices { automatic: automatic_check(&store)?, saved_channel: preferences.channel })
}

async fn check_line(
    tag: &str,
    channel: UpdateChannel,
    report: &mut Version,
) -> Result<String, Failure> {
    Ok(match check_for_update(tag, channel).await? {
        UpdateCheck::UpToDate if awaits_stable(channel, tag) => WAITS_FOR_STABLE.to_owned(),
        UpdateCheck::UpToDate => UP_TO_DATE.to_owned(),
        UpdateCheck::NotPublished => NOT_PUBLISHED.to_owned(),
        UpdateCheck::Available(update) => {
            let way = way_text(&update.way);
            let line = format!("{} available: {way}", update.version);
            report.available = Some(update.version);
            report.way = Some(way);
            line
        }
    })
}

pub async fn run(
    check: bool,
    channel: Option<ChannelChoice>,
    automatic: Option<CheckSwitch>,
) -> Result<Output, Failure> {
    let mut report = Version {
        version: crate::version_label(),
        release_tag: RELEASE_TAG,
        available: None,
        way: None,
        automatic: None,
        channel: None,
    };
    let mut text = format!("{}\n", report.version);
    if check || channel.is_some() || automatic.is_some() {
        let choices = choices(channel, automatic)?;
        report.automatic = Some(choices.automatic);
        let checking = if choices.automatic { "on" } else { "off" };
        text.push_str(&format!("checking for new versions: {checking}\n"));
        let line = match RELEASE_TAG {
            None => check.then(|| LOCAL_BUILD.to_owned()),
            Some(tag) => {
                let channel = update_channel(choices.saved_channel, tag);
                report.channel = Some(channel);
                text.push_str(&format!("channel: {}\n", channel_name(channel)));
                match (check, choices.automatic) {
                    (false, _) => None,
                    (true, false) => Some(CHECK_OFF.to_owned()),
                    (true, true) => Some(check_line(tag, channel, &mut report).await?),
                }
            }
        };
        if let Some(line) = line {
            text.push_str(&line);
            text.push('\n');
        }
    }
    Output::new(COMMAND, &report, text)
}
