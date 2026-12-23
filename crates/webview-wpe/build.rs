// NGG-4180: pkg-config path for the headless WPE Platform FFI foundation.
const WPE_PLATFORM: &str = "wpe-platform-2.0";
const WPE_PLATFORM_HEADLESS: &str = "wpe-platform-headless-2.0";
const WPE_WEBKIT: &str = "wpe-webkit-2.0";

fn main() -> Result<(), pkg_config::Error> {
    pkg_config::Config::new().probe(WPE_PLATFORM)?;
    pkg_config::Config::new().probe(WPE_PLATFORM_HEADLESS)?;
    pkg_config::Config::new().probe(WPE_WEBKIT)?;
    println!("cargo:rerun-if-changed=build.rs");
    Ok(())
}
