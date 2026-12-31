use shared_types::preview::DeployedPreview;

pub const MAX_DEPLOYMENT_ADDRESS_BYTES: usize = 2048;

pub fn deployed_preview(address: &str) -> Option<DeployedPreview> {
    if address.len() > MAX_DEPLOYMENT_ADDRESS_BYTES {
        return None;
    }
    let url = reqwest::Url::parse(address).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let name = url.host_str()?;
    let host = match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name.to_owned(),
    };
    Some(DeployedPreview { address: url.to_string(), host })
}
