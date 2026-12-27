macro_rules! package {
    () => {
        "gitvane-agent-guest"
    };
}

pub const GUEST_PACKAGE_SUFFIX: &str = concat!("/", package!());
pub const GUEST_REPOSITORY_PATH: &str = concat!("exploshot/", package!());
pub const GUEST_BLOB_PATH_PREFIX: &str = concat!("/v2/exploshot/", package!(), "/");
pub const GUEST_REPOSITORY: &str = concat!("ghcr.io/exploshot/", package!());
pub const GUEST_REFERENCE_PREFIX: &str = concat!("ghcr.io/exploshot/", package!(), "@sha256:");
pub const GUEST_TOKEN_ENDPOINT: &str = concat!(
    "https://ghcr.io/token?scope=repository:exploshot/",
    package!(),
    ":pull&service=ghcr.io"
);
