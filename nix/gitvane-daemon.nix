{ pkgs, crane }:

let
  staticPkgs = pkgs.pkgsStatic;
  target = staticPkgs.stdenv.hostPlatform.rust.rustcTarget;
  toolchainFile = (builtins.fromTOML (builtins.readFile ../rust-toolchain.toml)).toolchain;
  build = import ./cached-rust.nix {
    inherit crane;
    pkgs = staticPkgs;
    rustToolchain = p: p.rust-bin.fromRustupToolchain (toolchainFile // { targets = [ target ]; });
  };
  package = "gitvane-daemon";
  verifier = "verify_daemon_bundle";
  profile = (builtins.fromTOML (builtins.readFile ../Cargo.toml)).profile.daemon-release;
  guestPins = "crates/workspace-runtime/src/guest_image_pins.txt";
in
build {
  pname = package;
  cargoArgs = [ "--package" package "--bins" ];
  dontFixup = true;
  doNotRemoveReferencesToVendorDir = true;
  doNotRemoveReferencesToRustToolchain = true;
  nativeBuildInputs = [ staticPkgs.pkg-config pkgs.python3 ];
  buildInputs = [ staticPkgs.openssl staticPkgs.zlib ];
  env = {
    OPENSSL_STATIC = "1";
    OPENSSL_NO_VENDOR = "1";
    LIBZ_SYS_STATIC = "1";
    PKG_CONFIG_ALLOW_CROSS = "1";
    CARGO_PROFILE_RELEASE_LTO = profile.lto;
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS = toString profile.codegen-units;
  } // pkgs.lib.optionalAttrs staticPkgs.stdenv.hostPlatform.isAarch64 {
    "CFLAGS_${builtins.replaceStrings [ "-" ] [ "_" ] target}" = "-mno-outline-atomics";
  };
  postInstall = ''
    removeReferencesToRustToolchain "$out"
    removeReferencesToVendoredSources "$out" "$cargoVendorDir"
    bundle="$out/daemon-bundles/${target}"
    mkdir -p "$bundle"
    mv "$out/bin/${package}" "$bundle/${package}"
    "$bundle/${package}" --probe > probe.json
    python3 -I tools/ci/daemon_bundle.py "$bundle" ${target} Cargo.toml "$out/bin/${verifier}" probe.json ${guestPins}
    rm -r "$out/bin"
  '';
  meta.platforms = [ "x86_64-linux" "aarch64-linux" ];
}
