{ pkgs, rustToolchain, runtimeLibraries, daemonBundle }:

let
  rustPlatform = pkgs.makeRustPlatform {
    cargo = rustToolchain;
    rustc = rustToolchain;
  };
  package = "gitvane-gpui";
  features = "runtime-shaders";
  resourceDirectoryVariable = "GITVANE_RESOURCE_DIR";
  driverRoot = "/run/opengl-driver";
  libraries = runtimeLibraries ++ [ pkgs.libglvnd ];
  mesa = pkgs.mesa;
in
rustPlatform.buildRustPackage {
  pname = package;
  version = (builtins.fromTOML (builtins.readFile ../Cargo.toml)).workspace.package.version;
  src = pkgs.lib.cleanSource ../.;
  cargoLock.lockFile = ../Cargo.lock;
  buildFeatures = [ features ];
  cargoBuildFlags = [ "--package" package ];
  doCheck = false;
  nativeBuildInputs = [ pkgs.pkg-config pkgs.makeWrapper pkgs.patchelf pkgs.addDriverRunpath ];
  buildInputs = runtimeLibraries ++ [ pkgs.openssl pkgs.zlib ];
  postFixup = ''
    patchelf --add-rpath ${pkgs.lib.makeLibraryPath libraries} $out/bin/${package}
    addDriverRunpath $out/bin/${package}
    wrapProgram $out/bin/${package} --set-default ${resourceDirectoryVariable} ${daemonBundle} --run '
      if [ ! -d ${driverRoot} ]; then
        export VK_DRIVER_FILES="''${VK_DRIVER_FILES:-${mesa}/share/vulkan/icd.d}"
        export __EGL_VENDOR_LIBRARY_FILENAMES="''${__EGL_VENDOR_LIBRARY_FILENAMES:-${mesa}/share/glvnd/egl_vendor.d/50_mesa.json}"
        export LIBGL_DRIVERS_PATH="''${LIBGL_DRIVERS_PATH:-${mesa}/lib/dri}"
      fi'
  '';
  meta.mainProgram = package;
}
