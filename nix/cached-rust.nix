{ pkgs, crane, rustToolchain }:

{ pname, cargoArgs, buildInputs, nativeBuildInputs, env, ... }@args:

let
  craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;
  src = pkgs.lib.cleanSource ../.;
  vendor = pkgs.lib.cleanSource (../. + "/vendor");
  dummySrc = craneLib.mkDummySrc {
    cleanCargoTomlFilter = path: path != [ "test" ] && craneLib.filters.cargoTomlDefault path;
    src = pkgs.lib.cleanSourceWith {
      inherit src;
      filter = path: type: type != "directory" || baseNameOf path != "vendor";
    };
    extraDummyScript = ''
      cp -R ${vendor} "$out/vendor"
    '';
  };
  common = {
    inherit pname buildInputs nativeBuildInputs env;
    version = (builtins.fromTOML (builtins.readFile ../Cargo.toml)).workspace.package.version;
    cargoVendorDir = craneLib.vendorCargoDeps { inherit src; };
    cargoExtraArgs = pkgs.lib.escapeShellArgs ([ "--locked" ] ++ cargoArgs);
    doCheck = false;
  };
  cargoArtifacts = craneLib.buildDepsOnly (common // {
    inherit dummySrc;
    buildPhaseCargoCommand = "cargoWithProfile build ${common.cargoExtraArgs}";
  });
in
craneLib.buildPackage (builtins.removeAttrs args [ "cargoArgs" "buildCommit" ] // common // {
  inherit src cargoArtifacts;
  passthru = { inherit cargoArtifacts; };
  env = env // pkgs.lib.optionalAttrs (args ? buildCommit) {
    GITVANE_BUILD_COMMIT = args.buildCommit;
  };
})
