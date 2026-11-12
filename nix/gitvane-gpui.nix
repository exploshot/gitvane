{ pkgs, rustToolchain, runtimeLibraries }:

let
  rustPlatform = pkgs.makeRustPlatform {
    cargo = rustToolchain;
    rustc = rustToolchain;
  };
  package = "gitvane-gpui";
  features = "runtime-shaders";
in
rustPlatform.buildRustPackage {
  pname = package;
  version = (builtins.fromTOML (builtins.readFile ../Cargo.toml)).workspace.package.version;
  src = pkgs.lib.cleanSource ../.;
  cargoLock.lockFile = ../Cargo.lock;
  buildFeatures = [ features ];
  cargoBuildFlags = [ "--package" package ];
  doCheck = false;
  nativeBuildInputs = [ pkgs.pkg-config pkgs.cmake pkgs.clang pkgs.makeWrapper ];
  buildInputs = runtimeLibraries ++ [ pkgs.openssl pkgs.zlib ];
  postInstall = ''
    wrapProgram $out/bin/${package} \
      --prefix LD_LIBRARY_PATH : ${pkgs.lib.makeLibraryPath runtimeLibraries}
  '';
  meta.mainProgram = package;
}
