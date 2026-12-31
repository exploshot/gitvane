{ pkgs, crane, rustToolchain, wpewebkit }:

let
  craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;
  src = pkgs.lib.fileset.toSource {
    root = ../.;
    fileset = pkgs.lib.fileset.unions [
      ../Cargo.toml
      ../crates/shared-errors
      ../crates/webview-wire
      ../crates/webview-wpe
    ];
  };
  version = (builtins.fromTOML (builtins.readFile ../crates/webview-wpe/Cargo.toml)).package.version;
in
craneLib.buildPackage {
  pname = "webview-wpe";
  inherit src version;
  cargoVendorDir = craneLib.vendorCargoDeps {
    inherit src;
    cargoLock = ../crates/webview-wpe/Cargo.lock;
  };
  cargoArtifacts = null;
  postUnpack = ''
    cd "$sourceRoot/crates/webview-wpe"
    sourceRoot="."
  '';
  GITVANE_WEBVIEW_BWRAP = "${pkgs.bubblewrap}/bin/bwrap";
  cargoExtraArgs = "--locked";
  cargoTestExtraArgs = "--test rules --test helper -- --nocapture";
  outputs = [ "out" "tests" ];
  nativeBuildInputs = [ pkgs.pkg-config pkgs.makeWrapper ];
  buildInputs = [ wpewebkit pkgs.libwpe pkgs.glib ];
  doCheck = true;
  preCheck = ''
    export HOME="$(mktemp -d)"
    export XDG_RUNTIME_DIR="$(mktemp -d)"
    chmod 0700 "$XDG_RUNTIME_DIR"
    export __EGL_VENDOR_LIBRARY_FILENAMES="${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json"
    export LIBGL_DRIVERS_PATH="${pkgs.mesa}/lib/dri"
    export GBM_BACKENDS_PATH="${pkgs.mesa}/lib/gbm"
  '';
  postCheck = ''
    cargo fmt --check -- --config-path ${../rustfmt.toml}
    cargo clippy --release --locked --all-targets --all-features -- -D warnings
  '';
  postInstall = ''
    cargo test --release --locked --features isolated-host --test page --no-run
    pages=$(find target/release/deps -maxdepth 1 -type f -executable -name 'page-*')
    test "$(printf '%s\n' "$pages" | wc -l)" = 1
    install -Dm755 "$pages" "$tests/libexec/page"
    makeWrapper "$tests/libexec/page" "$tests/bin/webview-page-tests" \
      --set GITVANE_WEBVIEW_HELPER "$out/bin/gitvane-webview" \
      --set __EGL_VENDOR_LIBRARY_FILENAMES "${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json" \
      --set LIBGL_DRIVERS_PATH "${pkgs.mesa}/lib/dri" \
      --set GBM_BACKENDS_PATH "${pkgs.mesa}/lib/gbm"
  '';
}
