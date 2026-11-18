{
  description = "NGG dev shell: Rust, node/pnpm, Tauri deps, Dagger, watchexec";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
    nixpkgs-unstable.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay.url = "github:oxalica/rust-overlay";
    rust-overlay.inputs.nixpkgs.follows = "nixpkgs";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, nixpkgs-unstable, rust-overlay, flake-utils }:
    flake-utils.lib.eachSystem
      [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ]
      (system:
        let
          overlays = [ rust-overlay.overlays.default ];
          pkgs = import nixpkgs { inherit system overlays; };
          claudeCodeAllowUnfreePredicate = pkg:
            builtins.elem (pkgs.lib.getName pkg) [ "claude-code" ];
          pkgsUnstable = import nixpkgs-unstable {
            inherit system;
            config.allowUnfreePredicate = claudeCodeAllowUnfreePredicate;
          };
          unstableSupportsSystem = !(pkgs.stdenv.isDarwin && pkgs.stdenv.isx86_64);
          rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          nodeRuntime =
            if pkgs.lib.versionAtLeast pkgs.nodejs_22.version "22.13"
            then pkgs.nodejs_22
            else throw "pnpm 11 requires Node.js >=22.13; pinned nixpkgs provides ${pkgs.nodejs_22.version}";
          pnpmVersion = "11.25.0";
          pnpmCli = pkgs.stdenvNoCC.mkDerivation {
            pname = "pnpm";
            version = pnpmVersion;
            src = pkgs.fetchurl {
              url = "https://registry.npmjs.org/pnpm/-/pnpm-${pnpmVersion}.tgz";
              hash = "sha512-XN6SW08HX3Jetx+64YpC/+eEUkeJ8ZthxzHLhyHsKKruFg4BqNWvT+2ypCzb8wDv4j2zVrDUoXtNY+EfirfJVg==";
            };
            nativeBuildInputs = [ pkgs.makeWrapper ];
            dontConfigure = true;
            dontBuild = true;
            dontPatchShebangs = true;
            installPhase = ''
              mkdir -p $out/lib/node_modules/pnpm $out/bin
              cp -R . $out/lib/node_modules/pnpm/
              makeWrapper ${nodeRuntime}/bin/node $out/bin/pnpm \
                --add-flags "$out/lib/node_modules/pnpm/bin/pnpm.mjs"
              makeWrapper ${nodeRuntime}/bin/node $out/bin/pnpx \
                --add-flags "$out/lib/node_modules/pnpm/bin/pnpx.mjs"
              ln -s pnpm $out/bin/pn
              ln -s pnpx $out/bin/pnx
            '';
          };

          daggerVersion = "0.21.9";
          daggerSources = {
            x86_64-linux = {
              url = "https://github.com/dagger/dagger/releases/download/v${daggerVersion}/dagger_v${daggerVersion}_linux_amd64.tar.gz";
              sha256 = "33eea0b08d6be444bada18e64b2216459100d6070abcb4b5345cee40c9fff982";
            };
            aarch64-linux = {
              url = "https://github.com/dagger/dagger/releases/download/v${daggerVersion}/dagger_v${daggerVersion}_linux_arm64.tar.gz";
              sha256 = "3bc8334ccde404f66f0a8e29807e4327c7893990c3211691680c5f07f8273f3a";
            };
            x86_64-darwin = {
              url = "https://github.com/dagger/dagger/releases/download/v${daggerVersion}/dagger_v${daggerVersion}_darwin_amd64.tar.gz";
              sha256 = "2ed6e998d820bfb4800ed5644e1b9586f03078b14243c7fdf3bdd9e0eb0d5bfe";
            };
            aarch64-darwin = {
              url = "https://github.com/dagger/dagger/releases/download/v${daggerVersion}/dagger_v${daggerVersion}_darwin_arm64.tar.gz";
              sha256 = "551a4d5432860547bf4f088181cbd0902668289171959de97568ea0f0ecb35ee";
            };
          };
          daggerSrc = daggerSources.${system} or (throw "dagger-cli: unsupported system ${system}");
          daggerCli = pkgs.stdenv.mkDerivation {
            pname = "dagger-cli";
            version = daggerVersion;
            src = pkgs.fetchurl { inherit (daggerSrc) url sha256; };
            sourceRoot = ".";
            dontBuild = true;
            dontConfigure = true;
            installPhase = ''
              mkdir -p $out/bin
              install -m755 dagger $out/bin/dagger
            '';
          };

          linuxTauriDeps = with pkgs;
            lib.optionals stdenv.isLinux [
              webkitgtk_4_1
              gtk3
              cairo
              gdk-pixbuf
              glib
              dbus
              openssl
              librsvg
              libsoup_3
              patchelf
              desktop-file-utils
              shared-mime-info
              gsettings-desktop-schemas
            ];

          linuxGpuiDeps = with pkgs;
            lib.optionals stdenv.isLinux [
              libxkbcommon
              wayland
              libxcb
              libx11
              vulkan-loader
              fontconfig
              freetype
            ];

          darwinTauriDeps = with pkgs;
            lib.optionals stdenv.isDarwin [ apple-sdk_15 ];
        in
        {
          packages = pkgs.lib.optionalAttrs pkgs.stdenv.isLinux {
            gitvane-daemon = import ./nix/gitvane-daemon.nix { inherit pkgs; };
            gitvane-resources = import ./nix/gitvane-resources.nix {
              inherit pkgs;
              daemonBundle = self.packages.${system}.gitvane-daemon;
              cloudHypervisor = self.packages.${system}.cloud-hypervisor-sidecar;
              virtiofsd = self.packages.${system}.virtiofsd-sidecar;
            };
            gitvane-gpui = import ./nix/gitvane-gpui.nix {
              inherit pkgs rustToolchain;
              resources = self.packages.${system}.gitvane-resources;
              runtimeLibraries = linuxGpuiDeps;
            };
            agent-guest-image = import ./nix/agent-guest-image.nix {
              inherit pkgs pkgsUnstable rustToolchain system;
              nixpkgsRevision = nixpkgs.rev;
            };
            guest-image-report-python = pkgs.python3;
            cloud-hypervisor-sidecar = import ./nix/agent-sidecars.nix {
              inherit pkgs;
              name = "cloud-hypervisor";
              package = pkgs.pkgsStatic.cloud-hypervisor.overrideAttrs (previous: {
                cargoTestFlags = previous.cargoTestFlags ++ [
                  "--skip=raw_async_aio::unit_tests::test_punch_hole"
                  "--skip=raw_async_aio::unit_tests::test_punch_hole_multiple_operations"
                  "--skip=raw_async_aio::unit_tests::test_write_zeroes"
                  "--skip=raw_disk::unit_tests::aio_backend_disables_batch_requests"
                  "--skip=raw_disk::unit_tests::try_clone_preserves_aio_backend"
                ];
              });
            };
            virtiofsd-sidecar = import ./nix/agent-sidecars.nix {
              inherit pkgs;
              name = "virtiofsd";
              package = if pkgs.stdenv.hostPlatform.isAarch64 then
                pkgs.pkgsStatic.virtiofsd.override {
                  libcap_ng = pkgs.pkgsStatic.libcap_ng.overrideAttrs (previous: {
                    env = (previous.env or { }) // {
                      NIX_CFLAGS_COMPILE = "-mno-outline-atomics";
                    };
                  });
                }
              else pkgs.pkgsStatic.virtiofsd;
            };
          };

          apps = pkgs.lib.optionalAttrs pkgs.stdenv.isLinux rec {
            gitvane-gpui = flake-utils.lib.mkApp { drv = self.packages.${system}.gitvane-gpui; };
            default = gitvane-gpui;
          };

          devShells.default = pkgs.mkShell {
            buildInputs = [
              rustToolchain
              nodeRuntime
              pnpmCli
              daggerCli
              pkgs.git
              pkgs.watchexec
              pkgs.pkg-config
              pkgs.openssl
              pkgs.direnv
              pkgs.python3
              pkgs.oras
              pkgs.cosign
            ] ++ linuxTauriDeps ++ linuxGpuiDeps ++ darwinTauriDeps
            ++ pkgs.lib.optionals unstableSupportsSystem [ pkgsUnstable.claude-code ];

            shellHook = ''
              export PATH="$PWD/tools/youtrack:$PWD/tools/agent-queue:$PWD/tools/shims:${pkgs.git}/bin:${nodeRuntime}/bin:${pnpmCli}/bin:$PATH:$HOME/.local/bin"
              export NGG_GIT_REAL_BIN="${pkgs.git}/bin/git"
              NGG_GIT_EXEC_PATH="$(python3 "$PWD/tools/shims/git-exec-setup" "$NGG_GIT_REAL_BIN")" || exit 1
              export GIT_EXEC_PATH="$NGG_GIT_EXEC_PATH"
            '' + pkgs.lib.optionalString pkgs.stdenv.isLinux ''
              export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath linuxGpuiDeps}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
              export XDG_DATA_DIRS="$GSETTINGS_SCHEMAS_PATH''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
              export __EGL_VENDOR_LIBRARY_FILENAMES="${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json"
              export LIBGL_DRIVERS_PATH="${pkgs.mesa}/lib/dri"
              export GBM_BACKENDS_PATH="${pkgs.mesa}/lib/gbm"
            '';
          };
        });
}
