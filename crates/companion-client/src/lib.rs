mod client;
mod host;
mod pairing;
mod wire;

pub use client::{CompanionClient, ConnectionState};
pub use host::PairedHost;
pub use pairing::{Pairing, PendingPairing, pair};
pub use shared_types::companion::PairingLink;
pub use team_docs::{DeviceId, DeviceKey, KeyVault};
pub use wire::{RunEvent, RunWatch};
