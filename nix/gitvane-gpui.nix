{ pkgs, rustToolchain, runtimeLibraries, resources, buildCommit }:

let
  rustPlatform = pkgs.makeRustPlatform {
    cargo = rustToolchain;
    rustc = rustToolchain;
  };
  package = "gitvane-gpui";
  features = "runtime-shaders";
  binaries = [ "gitvane-gpui" "gv" "gitvane-structural-helper" ];
  packages = [ package "gitvane-cli" "git-engine" ];
  runtimeTools = [ pkgs.git pkgs.openssh pkgs.xdg-utils pkgs.ffmpeg ];
  driverRoot = "/run/opengl-driver";
  libraries = runtimeLibraries ++ [ pkgs.libglvnd ];
  mesa = pkgs.mesa;
in
rustPlatform.buildRustPackage {
  pname = package;
  version = (builtins.fromTOML (builtins.readFile ../Cargo.toml)).workspace.package.version;
  src = pkgs.lib.cleanSource ../.;
  cargoLock.lockFile = ../Cargo.lock;
  buildFeatures = [ "${package}/${features}" ];
  cargoBuildFlags =
    pkgs.lib.concatMap (name: [ "--package" name ]) packages
    ++ pkgs.lib.concatMap (name: [ "--bin" name ]) binaries;
  doCheck = false;
  env = {
    CARGO_PROFILE_RELEASE_LTO = "thin";
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16";
    CARGO_PROFILE_RELEASE_DEBUG = "0";
    GITVANE_BUILD_COMMIT = buildCommit;
  };
  nativeBuildInputs = [ pkgs.pkg-config pkgs.makeWrapper pkgs.patchelf pkgs.addDriverRunpath ];
  buildInputs = runtimeLibraries ++ [ pkgs.openssl pkgs.zlib ];
  postFixup = ''
    patchelf --add-rpath ${pkgs.lib.makeLibraryPath libraries} $out/bin/${package}
    addDriverRunpath $out/bin/${package}
    cp -r --no-preserve=mode,ownership ${resources}/lib $out/lib
    wrapProgram $out/bin/${package} --suffix PATH : ${pkgs.lib.makeBinPath runtimeTools} --run '
      if [ ! -d ${driverRoot} ]; then
        export VK_DRIVER_FILES="''${VK_DRIVER_FILES:-${mesa}/share/vulkan/icd.d}"
        export __EGL_VENDOR_LIBRARY_FILENAMES="''${__EGL_VENDOR_LIBRARY_FILENAMES:-${mesa}/share/glvnd/egl_vendor.d/50_mesa.json}"
        export LIBGL_DRIVERS_PATH="''${LIBGL_DRIVERS_PATH:-${mesa}/lib/dri}"
      fi'
  '';
  meta.mainProgram = package;
}
