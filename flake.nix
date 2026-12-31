{
  description = "GitVane dev shell: Rust, GPUI deps, Dagger, watchexec";

  inputs = {
    self.submodules = true;
    crane.url = "github:ipetkov/crane/v0.24.0";
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
    nixpkgs-unstable.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay.url = "github:oxalica/rust-overlay";
    rust-overlay.inputs.nixpkgs.follows = "nixpkgs";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, crane, nixpkgs, nixpkgs-unstable, rust-overlay, flake-utils }:
    flake-utils.lib.eachSystem
      [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ]
      (system:
        let
          overlays = [ rust-overlay.overlays.default ];
          pkgs = import nixpkgs { inherit system overlays; };
          pkgsUnstable = import nixpkgs-unstable { inherit system; };
          rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          daggerVersion = "0.21.12";
          daggerSources = {
            x86_64-linux = {
              url = "https://github.com/dagger/dagger/releases/download/v${daggerVersion}/dagger_v${daggerVersion}_linux_amd64.tar.gz";
              sha256 = "1c8a2949b461c488506e5e668d6e3a0ff3b90ad588fb151f9a8fe77845bc9d7f";
            };
            aarch64-linux = {
              url = "https://github.com/dagger/dagger/releases/download/v${daggerVersion}/dagger_v${daggerVersion}_linux_arm64.tar.gz";
              sha256 = "922a6644d91f1e0db6d86bd3ffd6d4ffe9624c1b776d780198dbd5f4fcb2cf9f";
            };
            x86_64-darwin = {
              url = "https://github.com/dagger/dagger/releases/download/v${daggerVersion}/dagger_v${daggerVersion}_darwin_amd64.tar.gz";
              sha256 = "bfe036218d3ce8d19b3d46e2c8124e3dd6fc7a7b6c7c1c991c2e249f5bbdee16";
            };
            aarch64-darwin = {
              url = "https://github.com/dagger/dagger/releases/download/v${daggerVersion}/dagger_v${daggerVersion}_darwin_arm64.tar.gz";
              sha256 = "61617d1843006466f516c4858f919819082957a7d136c878ae9ffddd193e0d59";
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

          linuxGpuiDeps = with pkgs;
            lib.optionals stdenv.isLinux [
              alsa-lib
              libxkbcommon
              wayland
              libxcb
              libx11
              vulkan-loader
              fontconfig
              freetype
            ];

          linuxWpeDeps = pkgs.lib.optionals pkgs.stdenv.isLinux [
            self.packages.${system}.wpewebkit
            pkgs.libwpe
          ];

          darwinDeps = with pkgs;
            lib.optionals stdenv.isDarwin [ apple-sdk_15 ];
        in
        {
          packages = pkgs.lib.optionalAttrs pkgs.stdenv.isLinux {
            gitvane-daemon = import ./nix/gitvane-daemon.nix { inherit pkgs crane; };
            wpewebkit = import ./nix/wpewebkit.nix { inherit pkgs; };
            webview-wpe = import ./nix/webview-wpe.nix {
              inherit pkgs crane rustToolchain;
              wpewebkit = self.packages.${system}.wpewebkit;
            };
            gitvane-resources = import ./nix/gitvane-resources.nix {
              inherit pkgs;
              daemonBundle = self.packages.${system}.gitvane-daemon;
              cloudHypervisor = self.packages.${system}.cloud-hypervisor-sidecar;
              virtiofsd = self.packages.${system}.virtiofsd-sidecar;
            };
            gitvane-gpui-deps = self.packages.${system}.gitvane-gpui.cargoArtifacts;
            gitvane-daemon-deps = self.packages.${system}.gitvane-daemon.cargoArtifacts;
            gitvane-gpui = import ./nix/gitvane-gpui.nix {
              inherit pkgs crane rustToolchain;
              resources = self.packages.${system}.gitvane-resources;
              runtimeLibraries = linuxGpuiDeps;
              webviewWpe = self.packages.${system}.webview-wpe;
              buildCommit = self.shortRev or (pkgs.lib.removeSuffix "-dirty" (self.dirtyShortRev or ""));
            };
            agent-guest-image = import ./nix/agent-guest-image.nix {
              inherit pkgs pkgsUnstable rustToolchain system;
              nixpkgsRevision = nixpkgs.rev;
            };
            guest-image-report-python = pkgs.python3;
            guest-image-squashfs-tools = pkgs.squashfsTools;
            guest-image-sources = import ./nix/guest-image-sources.nix {
              inherit pkgs pkgsUnstable rustToolchain;
            };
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

          devShells = {
            default = pkgs.mkShell {
              buildInputs = [
                rustToolchain
                daggerCli
                pkgs.git
                pkgs.watchexec
                pkgs.pkg-config
                pkgs.openssl
                pkgs.direnv
                pkgs.python3
                pkgs.oras
                pkgs.cosign
              ] ++ linuxGpuiDeps ++ darwinDeps;

              shellHook = ''
                export PATH="${pkgs.git}/bin:$PATH:$HOME/.local/bin"
                export NGG_GIT_REAL_BIN="${pkgs.git}/bin/git"
                root="$(git rev-parse --show-toplevel 2>/dev/null)"
                if [ -n "$root" ] && cmp -s "$root/flake.nix" ${./flake.nix} \
                  && [ -f "$root/.envrc.local" ] && [ -z "$(git -C "$root" ls-files -- ':(icase).envrc.local')" ]; then
                  . "$root/.envrc.local"
                fi
                unset root
              '' + pkgs.lib.optionalString pkgs.stdenv.isLinux ''
                export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath linuxGpuiDeps}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
                export __EGL_VENDOR_LIBRARY_FILENAMES="${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json"
                export LIBGL_DRIVERS_PATH="${pkgs.mesa}/lib/dri"
                export GBM_BACKENDS_PATH="${pkgs.mesa}/lib/gbm"
              '';
            };
          } // pkgs.lib.optionalAttrs pkgs.stdenv.isLinux {
            webview = pkgs.mkShell {
              inputsFrom = [ self.devShells.${system}.default ];
              buildInputs = linuxWpeDeps;
              shellHook = ''
                export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath linuxWpeDeps}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
                export GITVANE_WEBVIEW_BWRAP="${pkgs.bubblewrap}/bin/bwrap"
              '';
            };
          };
        });
}
