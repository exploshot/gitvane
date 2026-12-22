{ pkgs, crane, rustToolchain }:

{ pname, cargoArgs, buildInputs, nativeBuildInputs, env, ... }@args:

let
  craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;
  inputs = [
    "Cargo.toml" "Cargo.lock" "rust-toolchain.toml" ".cargo"
    "LICENSE" "NOTICE" "THIRD_PARTY_NOTICES.txt" "crates" "vendor"
    "nix/guest-commands.json" "nix/egress-timeouts.json" "tools/ci/daemon_bundle.py"
  ];
  src = pkgs.lib.cleanSourceWith {
    src = ../.;
    filter = path: type:
      let relative = pkgs.lib.removePrefix (toString ../. + "/") path;
      in pkgs.lib.cleanSourceFilter path type && builtins.any (input:
        relative == input || pkgs.lib.hasPrefix (input + "/") relative
        || (type == "directory" && pkgs.lib.hasPrefix (relative + "/") input)
      ) inputs;
  };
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
