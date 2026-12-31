use shared_types::preview::DeployedPreview;
use shared_types::preview_backend::web_address;

pub fn deployed_preview(address: &str) -> Option<DeployedPreview> {
    let url = web_address(address).filter(|url| url.scheme() == "https")?;
    let name = url.host_str()?;
    let host = match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name.to_owned(),
    };
    Some(DeployedPreview { address: url.to_string(), host })
}
