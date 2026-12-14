{ pkgs, crane, rustToolchain, runtimeLibraries, resources, buildCommit }:

let
  build = import ./cached-rust.nix { inherit pkgs crane rustToolchain; };
  package = "gitvane-gpui";
  features = "runtime-shaders";
  binaries = [ "gitvane-gpui" "gv" "gitvane-structural-helper" ];
  packages = [ package "gitvane-cli" "git-engine" ];
  runtimeTools = [ pkgs.git pkgs.openssh pkgs.xdg-utils ];
  driverRoot = "/run/opengl-driver";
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
