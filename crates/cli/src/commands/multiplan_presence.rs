use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gitvane_core::space_presence::{drive_presence, exchange_programme_presence};
use gitvane_core::team_document_endpoint::{
    bind_team_endpoint, local_key_vault, require_free_identity,
};
use serde::Serialize;
use shared_types::PointerSharing;
use store::SqlStore;
use workspace_runtime::multiplan_imports::current_analysis;
use workspace_runtime::operational_settings::app_settings;
use workspace_runtime::space_presence::{Followed, SpacePresence};
use workspace_runtime::space_programmes::find_shared_programme;
use workspace_runtime::team_identity::local_device;

use crate::copy;
use crate::reply::{Failure, Output};
use crate::views::sanitize;

const COMMAND: &str = "multiplan.presence";
const LISTEN: Duration = Duration::from_secs(5);

#[derive(Serialize)]
struct Shown {
    programme: String,
    members: Vec<Member>,
}

#[derive(Serialize)]
struct Member {
    device: String,
    name: String,
    typing: bool,
}

pub async fn run(store: Arc<SqlStore>, programme: String) -> Result<Output, Failure> {
    let vault = Arc::new(local_key_vault());
    let shared = find_shared_programme(Arc::clone(&store), vault.clone(), &programme).await?;
    if shared.is_none() {
        current_analysis(&store, &programme, None).await?;
    }
    require_free_identity(&store)?;
    let room = Arc::new(SpacePresence::new(Arc::clone(&store), vault));
    let key = local_device(&local_key_vault())?;
    let trusted = Arc::clone(&store);
    let (endpoint, host) = bind_team_endpoint(
        &key,
        move || store::list_all_trusted_devices(&trusted),
        Some(Arc::clone(&room)),
        Arc::clone(&store),
        crate::BUILD_ACCOUNT_RELAY_URL,
    )
    .await?;
    let endpoint = Arc::new(endpoint);
    let listened = async {
        let followed = room.follow(Some(&programme))?;
        let driver = (followed == Followed::Joined).then(|| {
            tokio::spawn(drive_presence(
                Arc::clone(&endpoint),
                Arc::clone(&host),
                Arc::clone(&room),
                Arc::clone(&store),
            ))
        });
        endpoint.relay_settled().await;
        let (exchanged, ()) = tokio::join!(
            exchange_programme_presence(&endpoint, &host, &store, programme.clone()),
            tokio::time::sleep(LISTEN),
        );
        let present = room.present();
        let in_spaces = room.devices();
        if let Some(driver) = driver {
            driver.abort();
        }
        Ok::<_, Failure>((followed, exchanged?, present?, in_spaces?, room.failure()?))
    }
    .await;
    endpoint.close().await;
    let (followed, exchanged, present, in_spaces, room_failure) = listened?;
    let mut members: BTreeMap<String, Member> = exchanged
        .members
        .into_iter()
        .map(|member| {
            let device = member.device.to_hex();
            let name = member.state.display_name;
            (device.clone(), Member { device, name, typing: false })
        })
        .collect();
    for member in present {
        let device = member.author.device_id;
        let name = match member.author.label {
            Some(label) => label,
            None => device.clone(),
        };
        members.insert(device.clone(), Member { device, name, typing: member.typing });
    }
    let shown = Shown { programme, members: members.into_values().collect() };
    let mut text: String = shown
        .members
        .iter()
        .map(|member| {
            let typing = if member.typing {
                format!("\t{}", copy::MULTIPLAN_PRESENCE_TYPING)
            } else {
                String::new()
            };
            format!("{}\t{}{typing}\n", sanitize(&member.name), sanitize(&member.device))
        })
        .collect();
    if text.is_empty() {
        text.push_str(&format!("{}\n", copy::MULTIPLAN_PRESENCE_NOBODY));
    }
    let mut notes: Vec<String> = exchanged
        .unreached
        .into_iter()
        .map(|(peer, error)| {
            let peer = match peer {
                Some(peer) => peer.to_hex(),
                None => copy::MULTIPLAN_PRESENCE_PEER.to_owned(),
            };
            copy::multiplan_presence_unreached(peer, error)
        })
        .collect();
    match followed {
        Followed::Joined if !in_spaces.is_empty() => {
            notes.push(copy::MULTIPLAN_PRESENCE_RELAY.to_owned())
        }
        Followed::Joined => {}
        Followed::Unanswered => notes.push(copy::MULTIPLAN_PRESENCE_UNANSWERED.to_owned()),
        Followed::Apart => {
            if app_settings(&store)?.presence.show_pointer == PointerSharing::Off {
                notes.push(copy::MULTIPLAN_PRESENCE_OFF.to_owned());
            }
        }
    }
    notes.extend(room_failure.map(|error| error.to_string()));
    let warning = (!notes.is_empty()).then(|| notes.join("\n"));
    Ok(Output::new(COMMAND, &shown, text)?.with_warning(warning))
}
