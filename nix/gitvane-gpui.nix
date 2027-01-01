{ pkgs, crane, rustToolchain, runtimeLibraries, resources, webviewWpe, buildCommit }:

let
  build = import ./cached-rust.nix { inherit pkgs crane rustToolchain; };
  package = "gitvane-gpui";
  features = "runtime-shaders";
  binaries = [ "gitvane-gpui" "gv" "gitvane-structural-helper" ];
  packages = [ package "gitvane-cli" "engine-git" ];
  runtimeTools = [ pkgs.openssh pkgs.xdg-utils ];
  driverRoot = pkgs.addDriverRunpath.driverLink;
  libraries = runtimeLibraries ++ [ pkgs.libglvnd ];
  mesa = pkgs.mesa;
in
build {
  pname = package;
  inherit buildCommit;
  cargoArgs =
    [ "--features" "${package}/${features}" ]
    ++ pkgs.lib.concatMap (name: [ "--package" name ]) packages
    ++ pkgs.lib.concatMap (name: [ "--bin" name ]) binaries;
  env = {
    CARGO_PROFILE_RELEASE_LTO = "thin";
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16";
    CARGO_PROFILE_RELEASE_DEBUG = "0";
  };
  nativeBuildInputs = [ pkgs.pkg-config pkgs.makeWrapper pkgs.addDriverRunpath ];
  buildInputs = runtimeLibraries ++ [ pkgs.openssl pkgs.zlib ];
  postFixup = ''
    patchelf --add-rpath ${pkgs.lib.makeLibraryPath libraries} $out/bin/${package}
    addDriverRunpath $out/bin/${package}
    cp -r --no-preserve=mode,ownership ${resources}/lib $out/lib
    install -Dm755 ${webviewWpe}/bin/gitvane-webview $out/bin/gitvane-webview
    wrapProgram $out/bin/${package} --suffix PATH : ${pkgs.lib.makeBinPath runtimeTools} --run '
      if [ ! -d ${driverRoot} ]; then
        gitvane_default() {
          if [ -n "''${!1:-}" ]; then return; fi
          if [ -n "''${!1+set}" ]; then export "GITVANE_USER_$1="; fi
          export "$1=$2"
          export GITVANE_DRAWING_VARIABLES="''${GITVANE_DRAWING_VARIABLES:-} $1"
        }
        gitvane_default VK_DRIVER_FILES ${mesa}/share/vulkan/icd.d
        gitvane_default __EGL_VENDOR_LIBRARY_FILENAMES ${mesa}/share/glvnd/egl_vendor.d/50_mesa.json
        gitvane_default LIBGL_DRIVERS_PATH ${mesa}/lib/dri
        gitvane_default GBM_BACKENDS_PATH ${mesa}/lib/gbm
      fi'
  '';
  meta.mainProgram = package;
}
