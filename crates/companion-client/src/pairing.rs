use std::collections::BTreeSet;

use iroh::{Endpoint, SecretKey};
use shared_errors::{CompanionRejection, Error, Result, TransportCause};
use shared_types::companion::{
    CompanionCapability, CompanionReply, CompanionRequest, MAX_COMPANION_TEXT_CHARACTERS,
    PairingLink,
};
use team_docs::DeviceKey;
use zeroize::Zeroize;

use crate::host::{LOST_AFTER, PairedHost, Route, rejected};
use crate::wire::{Answers, Frame, accepted, encode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pairing {
    pub host: PairedHost,
    pub capabilities: BTreeSet<CompanionCapability>,
}

pub struct PendingPairing {
    host: PairedHost,
    endpoint: Endpoint,
    answers: Answers,
}

pub async fn pair(
    key: &DeviceKey,
    link: PairingLink,
    phone_name: String,
) -> Result<PendingPairing> {
    let PairingLink { node, mut secret, host, relay, addresses } = link;
    if phone_name.chars().count() > MAX_COMPANION_TEXT_CHARACTERS {
        secret.zeroize();
        return Err(rejected(CompanionRejection::MalformedRequest));
    }
    let mut request = CompanionRequest::Pair { secret, name: phone_name };
    let encoded = encode(&request);
    if let CompanionRequest::Pair { secret, .. } = &mut request {
        secret.zeroize();
    }
    let frame = encoded?;
    let host = PairedHost { node, name: host, relay, addresses };
    let route = Route::new(&host)?;
    let endpoint = route.bind(&SecretKey::from_bytes(key.secret_bytes())).await?;
    match announce(&route, &endpoint, &frame).await {
        Ok(answers) => Ok(PendingPairing { host, endpoint, answers }),
        Err(error) => {
            endpoint.close().await;
            Err(unpaired(error))
        }
    }
}

async fn announce(route: &Route, endpoint: &Endpoint, frame: &Frame) -> Result<Answers> {
    let connection = route.dial(endpoint).await?;
    let answers = Answers::ask(&connection, &route.fingerprint, frame).await?;
    let reply = tokio::time::timeout(LOST_AFTER, answers.one())
        .await
        .map_err(|_| route.lost(TransportCause::TimedOut))??;
    match accepted(reply)? {
        CompanionReply::Waiting => Ok(answers),
        _ => Err(answers.protocol()),
    }
}

impl PendingPairing {
    pub async fn confirmed(&self) -> Result<Pairing> {
        let confirmed = match self.answers.one().await.and_then(accepted) {
            Ok(CompanionReply::Paired { capabilities, .. }) => {
                Ok(Pairing { host: self.host.clone(), capabilities })
            }
            Ok(_) => Err(self.answers.protocol()),
            Err(error) => Err(unpaired(error)),
        };
        self.endpoint.close().await;
        confirmed
    }

    pub async fn cancel(&self) {
        self.endpoint.close().await;
    }
}

fn unpaired(error: Error) -> Error {
    match error {
        Error::Companion { reason: CompanionRejection::NotPaired } => {
            rejected(CompanionRejection::PairingRefused)
        }
        error => error,
    }
}
