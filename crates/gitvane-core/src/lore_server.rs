use std::net::Ipv6Addr;
use std::sync::Arc;

pub use engine_lore_wire::LoreHostQuestion;
use engine_lore_wire::{LoreAddress, LoreServer, LoreToken, refused};
use providers::contract::auth::ApiToken;
use providers::lore_tokens::{delete_lore_token, given_lore_token, lore_token, store_lore_token};
use shared_errors::{LoreRefusal, Result};
use store::SqlStore;
use workspace_runtime::lore::LoreRepository;
use workspace_runtime::lore_missing::LoreServers;

pub fn server_of(store: &SqlStore, lore: &LoreRepository) -> Result<LoreServer> {
    match engine_lore::configured_server(lore.root())? {
        Some(address) => server_at(store, &address),
        None => Err(refused(LoreRefusal::NoServer, lore.root().display().to_string())),
    }
}

pub fn servers(store: Arc<SqlStore>) -> LoreServers {
    Arc::new(move |lore: &LoreRepository| server_of(&store, lore))
}

pub fn server_at(store: &SqlStore, address: &str) -> Result<LoreServer> {
    let address = LoreAddress::parse(address)?;
    let confirmed = store::confirmed_lore_hosts(store)?;
    let server = LoreServer { url: address.url().to_owned(), confirmed, token: None };
    server.checked()?;
    let token = if address.takes_a_token() { lore_token(address.host())? } else { None };
    Ok(LoreServer { token, ..server })
}

pub fn confirm_host(store: &SqlStore, named: &str) -> Result<String> {
    let host = host_named(named)?;
    store::confirm_lore_host(store, &host)?;
    Ok(host)
}

pub fn forget_host(store: &SqlStore, named: &str) -> Result<bool> {
    let host = host_named(named)?;
    delete_lore_token(&host)?;
    store::forget_lore_host(store, &host)
}

pub fn sign_in(store: &SqlStore, named: &str, token: &LoreToken) -> Result<String> {
    let host = confirmed_host(store, named)?;
    store_lore_token(&host, token)?;
    Ok(host)
}

pub fn sign_in_with(store: &SqlStore, named: &str, token: &ApiToken) -> Result<String> {
    sign_in(store, named, &given_lore_token(token)?)
}

pub fn sign_out(named: &str) -> Result<String> {
    let host = host_named(named)?;
    delete_lore_token(&host)?;
    Ok(host)
}

fn confirmed_host(store: &SqlStore, named: &str) -> Result<String> {
    let host = host_named(named)?;
    if store::confirmed_lore_hosts(store)?.contains(&host) {
        return Ok(host);
    }
    Err(refused(LoreRefusal::HostNotConfirmed, host))
}

pub fn host_named(named: &str) -> Result<String> {
    let address = match LoreAddress::is_named_by(named) {
        true => LoreAddress::parse(named)?,
        false if named.parse::<Ipv6Addr>().is_ok() => {
            LoreAddress::parse(&format!("lores://[{named}]"))?
        }
        false => LoreAddress::parse(&format!("lores://{named}"))?,
    };
    Ok(address.host().to_owned())
}
