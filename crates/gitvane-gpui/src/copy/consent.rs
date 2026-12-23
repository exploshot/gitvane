pub const CONSENT_TITLE: &str = "Deploy GitVane to the remote host?";
pub const CONSENT_PREPARING: &str = "Preparing the deployment preview…";
pub const CONSENT_APPROVE: &str = "Approve";
pub const CONSENT_DECLINE: &str = "Decline";
pub const CONSENT_HOST: &str = "Host";
pub const CONSENT_USER: &str = "User";
pub const CONSENT_PORT: &str = "Port";
pub const CONSENT_HOST_KEY: &str = "Host key";
pub const CONSENT_PROXY_COMMAND: &str = "Proxy command";
pub const CONSENT_PROXY_JUMP: &str = "Proxy jump";
pub const CONSENT_ARTIFACT: &str = "Daemon";
pub const CONSENT_RESOURCES: &str = "Resource files";
pub const CONSENT_STAGING: &str = "Staging path";
pub const CONSENT_PREPARE_FAILED: &str = "Could not prepare the deployment preview";
pub const CONSENT_APPROVE_FAILED: &str = "Could not record the deployment approval";
pub const CONSENT_DECLINE_FAILED: &str = "Could not decline the deployment";
pub const CONSENT_CLEANUP_FAILED: &str = "A remote session did not shut down cleanly";
pub const REMOTE_KNOWN_HOSTS_UNAVAILABLE: &str = "SSH known hosts are unavailable";
pub const REMOTE_RESOURCES_UNAVAILABLE: &str = "Remote deployment resources are unavailable";
pub const CONSENT_PROTOCOL: &str = "Protocol version";
pub const CONSENT_DIGEST: &str = "SHA-256 digest";
pub const CONSENT_SIZE: &str = "Size";
pub const CONSENT_COPY_DIGEST: &str = "Copy digest";
pub const CONSENT_CLEANUP: &str = "Staging cleanup";
pub const CONSENT_RESOURCE_PREFIX: &str = "Resource";
const CONSENT_CLEANUP_REMOVED_AND_MAY_REMAIN: &str = "Staging files on the host are removed automatically once the daemon launches. If the upload is interrupted, the staging directory can be left behind and may need manual removal.";
const CONSENT_CLEANUP_REMOVED: &str =
    "Staging files on the host are removed automatically once the daemon launches.";
const CONSENT_CLEANUP_MAY_REMAIN: &str = "Staging files on the host are not guaranteed to be removed after launch, and an interrupted upload can leave the staging directory behind.";
const CONSENT_CLEANUP_NONE: &str =
    "GitVane does not guarantee staging files are removed from the host at any point.";

pub fn consent_cleanup(removed_after_launch: bool, may_remain: bool) -> &'static str {
    match (removed_after_launch, may_remain) {
        (true, true) => CONSENT_CLEANUP_REMOVED_AND_MAY_REMAIN,
        (true, false) => CONSENT_CLEANUP_REMOVED,
        (false, true) => CONSENT_CLEANUP_MAY_REMAIN,
        (false, false) => CONSENT_CLEANUP_NONE,
    }
}

const CONSENT_REMEMBERED: &str =
    "GitVane asks again if its host key, the user or the daemon changes.";
const CONSENT_ONE_CONNECTION: &str = "Its host key could not be read, so this approval is for this connection only and GitVane asks again next time.";

pub fn consent_scope(destination: &str, host_key_read: bool) -> String {
    let lifetime = if host_key_read { CONSENT_REMEMBERED } else { CONSENT_ONE_CONNECTION };
    format!(
        "Approving lets GitVane and the agents you start run commands on {destination}. {lifetime}"
    )
}

pub fn consent_bytes(length: u64) -> String {
    super::plural(length, "byte", "bytes")
}
