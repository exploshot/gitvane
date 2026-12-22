mod client;
mod host;
mod wire;

pub use client::{CompanionClient, ConnectionState, PairedComputer};
pub use host::PairedHost;
pub use shared_types::companion::{CompanionDeviceInfo, PairingLink};
pub use team_docs::{DeviceId, DeviceKey, KeyVault};
pub use wire::RunEvent;
