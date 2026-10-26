#[path = "src/guest_pin_records.rs"]
pub mod guest_pin_records;

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const COMMITTED_PINS: &str = "src/guest_image_pins.txt";
const OVERRIDE: &str = "GITVANE_DEV_GUEST_IMAGE_PINS";
const OUTPUT: &str = "guest_image_pins.txt";

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed={COMMITTED_PINS}");
    let profile =
        env::var("PROFILE").map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let override_path = match profile.as_str() {
        "debug" => {
            println!("cargo:rerun-if-env-changed={OVERRIDE}");
            env::var_os(OVERRIDE)
        }
        "release" => None,
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "unknown build profile")),
    };
    let source = match override_path.as_deref() {
        Some(value) if value.is_empty() => {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty dev guest pins path"));
        }
        Some(value) => {
            let path = PathBuf::from(value);
            let path = if path.is_absolute() {
                path
            } else {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(path)
            };
            println!("cargo:rerun-if-changed={}", path.display());
            path
        }
        None => PathBuf::from(COMMITTED_PINS),
    };
    let pins = fs::read_to_string(&source)?;
    let parsed = guest_pin_records::parse(&pins, None)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if override_path.is_some() {
        if parsed.repository == guest_pin_records::RELEASE_REPOSITORY {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "dev pins require a dev repository",
            ));
        }
        println!("cargo:rustc-env=GITVANE_DEV_GUEST_REPOSITORY={}", parsed.repository);
    } else if parsed.repository != guest_pin_records::RELEASE_REPOSITORY {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "committed pins require GHCR"));
    }
    let output = Path::new(
        &env::var_os("OUT_DIR")
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "OUT_DIR is missing"))?,
    )
    .join(OUTPUT);
    fs::write(output, pins)
}
