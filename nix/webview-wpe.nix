{ pkgs, crane, rustToolchain, wpewebkit }:

let
  craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;
  src = pkgs.lib.cleanSource ../crates/webview-wpe;
  version = (builtins.fromTOML (builtins.readFile ../crates/webview-wpe/Cargo.toml)).package.version;
  libexec = "${wpewebkit}/libexec/wpe-webkit-2.0";
in
craneLib.buildPackage {
  pname = "webview-wpe";
  inherit src version;
  cargoVendorDir = craneLib.vendorCargoDeps { inherit src; };
  cargoExtraArgs = "--locked";
  cargoTestExtraArgs = "--test headless_smoke";
  nativeBuildInputs = [ pkgs.pkg-config ];
  buildInputs = [ wpewebkit pkgs.libwpe pkgs.glib ];
  doCheck = true;
  preCheck = ''
    export HOME="$(mktemp -d)"
    export XDG_RUNTIME_DIR="$(mktemp -d)"
    chmod 0700 "$XDG_RUNTIME_DIR"
    export XDG_CACHE_HOME="$HOME/cache"
    export XDG_DATA_HOME="$HOME/share"
    export XDG_CONFIG_HOME="$HOME/config"
    export WEBKIT_EXEC_PATH="${libexec}"
    export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1
    export NO_AT_BRIDGE=1
    export __EGL_VENDOR_LIBRARY_FILENAMES="${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json"
    export LIBGL_DRIVERS_PATH="${pkgs.mesa}/lib/dri"
    export GBM_BACKENDS_PATH="${pkgs.mesa}/lib/gbm"
  '';
  postCheck = ''
    cargo fmt --check -- --config-path ${../rustfmt.toml}
    cargo clippy --release --locked --all-targets -- -D warnings
  '';
}
